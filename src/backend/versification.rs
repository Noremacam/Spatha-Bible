//! Official CrossWire SWORD Bible versification tables and resolution helpers.
//!
//! Versification book lists, chapter counts, and verse-per-chapter maxima are derived
//! from The SWORD Project's `canon*.h` headers (Copyright CrossWire Bible Society,
//! licensed under GPL-2.0-or-later, compatible with Spatha's GPL-2.0-or-later).

use std::fs;
use std::path::Path;

use super::bible_db::find_compressed_triplet;
use super::verse_key::{book_canonical_order, find_book, BibleBook};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersificationBook {
    pub osis: &'static str,
    pub chapters: u8,
}

#[derive(Debug, Clone, Copy)]
pub struct Versification {
    pub name: &'static str,
    pub ot_books: &'static [VersificationBook],
    pub nt_books: &'static [VersificationBook],
    pub vm: &'static [u8],
}

#[derive(Debug, Clone)]
pub struct ChapterSpec {
    pub book_name: &'static str,
    #[allow(dead_code)]
    pub osis: &'static str,
    pub chapter: u32,
    pub verse_count: u32,
    pub book_order: u32,
}

impl Versification {
    /// Looks up a SWORD versification system by name (e.g. `"NRSVA"`, `"Vulgate"`, `""` -> `KJV`).
    pub fn from_name(name: &str) -> Option<&'static Self> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Some(&Self::KJV);
        }
        if trimmed.eq_ignore_ascii_case("vulgate") {
            return Some(&Self::VULG);
        }
        Self::ALL
            .iter()
            .copied()
            .find(|v| v.name.eq_ignore_ascii_case(trimmed))
    }

    fn ot_chapter_count(&self) -> usize {
        self.ot_books.iter().map(|b| usize::from(b.chapters)).sum()
    }

    /// Expected total SWORD index slots in the Old Testament (`ot.bzv` / `ot.vss`).
    pub fn ot_entry_count(&self) -> usize {
        if self.ot_books.is_empty() {
            return 0;
        }
        let ot_ch = self.ot_chapter_count();
        let verse_sum: usize = self.vm[..ot_ch].iter().map(|&v| usize::from(v)).sum();
        2 + self.ot_books.len() + ot_ch + verse_sum
    }

    /// Expected total SWORD index slots in the New Testament (`nt.bzv` / `nt.vss`).
    pub fn nt_entry_count(&self) -> usize {
        if self.nt_books.is_empty() {
            return 0;
        }
        let ot_ch = self.ot_chapter_count();
        let nt_ch: usize = self.nt_books.iter().map(|b| usize::from(b.chapters)).sum();
        let verse_sum: usize = self.vm[ot_ch..ot_ch + nt_ch]
            .iter()
            .map(|&v| usize::from(v))
            .sum();
        2 + self.nt_books.len() + nt_ch + verse_sum
    }

    /// Resolves the versification system from `.conf` metadata, falling back to
    /// inspecting the on-disk OT/NT SWORD index sizes when `Versification=` is omitted.
    pub fn resolve(conf_versification: &str, data_dir: &Path, driver: &str) -> &'static Self {
        if !conf_versification.trim().is_empty() {
            if let Some(v) = Self::from_name(conf_versification) {
                return v;
            }
        }

        let (ot_entries, nt_entries) = inspect_testament_entry_counts(data_dir, driver);
        if ot_entries == 0 && nt_entries == 0 {
            return &Self::KJV;
        }

        let kjv_ot = Self::KJV.ot_entry_count();
        let kjv_nt = Self::KJV.nt_entry_count();
        if (ot_entries == 0 || ot_entries == kjv_ot) && (nt_entries == 0 || nt_entries == kjv_nt) {
            return &Self::KJV;
        }

        if ot_entries > 0 && nt_entries > 0 {
            if let Some(matched) = Self::ALL
                .iter()
                .copied()
                .find(|v| v.ot_entry_count() == ot_entries && v.nt_entry_count() == nt_entries)
            {
                return matched;
            }
        }

        if ot_entries > 0 && nt_entries == 0 {
            if let Some(matched) = Self::ALL
                .iter()
                .copied()
                .find(|v| v.ot_entry_count() == ot_entries && ot_entries != kjv_ot)
            {
                return matched;
            }
        }

        if nt_entries > 0 && ot_entries == 0 {
            if let Some(matched) = Self::ALL
                .iter()
                .copied()
                .find(|v| v.nt_entry_count() == nt_entries && nt_entries != kjv_nt)
            {
                return matched;
            }
        }

        &Self::KJV
    }

    /// Returns ordered chapter specs for the Old Testament (and OT-grouped Apocrypha).
    pub fn ot_chapters(&self) -> Vec<ChapterSpec> {
        let ot_ch = self.ot_chapter_count();
        build_chapter_specs(self.ot_books, &self.vm[..ot_ch])
    }

    /// Returns ordered chapter specs for the New Testament (and NT-grouped books such as `Vulg`).
    pub fn nt_chapters(&self) -> Vec<ChapterSpec> {
        let ot_ch = self.ot_chapter_count();
        build_chapter_specs(self.nt_books, &self.vm[ot_ch..])
    }

    /// Returns the ordered list of `BibleBook` metadata entries in this versification.
    pub fn books(&self) -> Vec<BibleBook> {
        self.ot_books
            .iter()
            .chain(self.nt_books.iter())
            .filter_map(|vb| {
                let mut book = find_book(vb.osis)?.clone();
                book.chapter_count = u32::from(vb.chapters);
                Some(book)
            })
            .collect()
    }

    /// Checks whether an OSIS book code belongs to this versification.
    pub fn contains_osis(&self, osis: &str) -> bool {
        let q = osis.trim();
        self.ot_books
            .iter()
            .chain(self.nt_books.iter())
            .any(|b| b.osis.eq_ignore_ascii_case(q))
    }

    /// Looks up the maximum verse number in `chapter` (1-based) for `osis` in this versification.
    pub fn chapter_verse_count(&self, osis: &str, chapter: u32) -> Option<u32> {
        if chapter == 0 {
            return None;
        }
        let mut offset = 0usize;
        for vb in self.ot_books.iter().chain(self.nt_books.iter()) {
            let ch_cnt = usize::from(vb.chapters);
            if vb.osis.eq_ignore_ascii_case(osis.trim()) {
                let ch_idx = (chapter - 1) as usize;
                if ch_idx < ch_cnt {
                    return Some(u32::from(self.vm[offset + ch_idx]));
                }
                return None;
            }
            offset += ch_cnt;
        }
        None
    }
}

fn build_chapter_specs(books: &[VersificationBook], vm_slice: &[u8]) -> Vec<ChapterSpec> {
    let mut specs = Vec::with_capacity(vm_slice.len());
    let mut vm_idx = 0usize;
    for vb in books {
        let book_name = find_book(vb.osis).map(|b| b.name).unwrap_or(vb.osis);
        let book_order = book_canonical_order(vb.osis).unwrap_or(u32::MAX);
        for ch in 1..=u32::from(vb.chapters) {
            let verse_count = u32::from(vm_slice[vm_idx]);
            vm_idx += 1;
            specs.push(ChapterSpec {
                book_name,
                osis: vb.osis,
                chapter: ch,
                verse_count,
                book_order,
            });
        }
    }
    specs
}

fn inspect_testament_entry_counts(data_dir: &Path, driver: &str) -> (usize, usize) {
    let drv = driver.trim().to_ascii_lowercase();
    let count_for = |prefix: &str| -> usize {
        match drv.as_str() {
            "ztext" | "zcom" => find_compressed_triplet(data_dir, prefix)
                .and_then(|(_, zv, _)| fs::metadata(zv).ok())
                .map_or(0, |m| (m.len() as usize) / 10),
            "ztext4" | "zcom4" => find_compressed_triplet(data_dir, prefix)
                .and_then(|(_, zv, _)| fs::metadata(zv).ok())
                .map_or(0, |m| (m.len() as usize) / 12),
            "rawtext" | "rawcom" => fs::metadata(data_dir.join(format!("{}.vss", prefix)))
                .ok()
                .map_or(0, |m| (m.len() as usize) / 6),
            "rawtext4" | "rawcom4" => fs::metadata(data_dir.join(format!("{}.vss", prefix)))
                .ok()
                .map_or(0, |m| (m.len() as usize) / 8),
            _ => 0,
        }
    };
    (count_for("ot"), count_for("nt"))
}

static OT_KJV: &[VersificationBook] = &[
    VersificationBook { osis: "Gen", chapters: 50 }, VersificationBook { osis: "Exod", chapters: 40 },
    VersificationBook { osis: "Lev", chapters: 27 }, VersificationBook { osis: "Num", chapters: 36 },
    VersificationBook { osis: "Deut", chapters: 34 }, VersificationBook { osis: "Josh", chapters: 24 },
    VersificationBook { osis: "Judg", chapters: 21 }, VersificationBook { osis: "Ruth", chapters: 4 },
    VersificationBook { osis: "1Sam", chapters: 31 }, VersificationBook { osis: "2Sam", chapters: 24 },
    VersificationBook { osis: "1Kgs", chapters: 22 }, VersificationBook { osis: "2Kgs", chapters: 25 },
    VersificationBook { osis: "1Chr", chapters: 29 }, VersificationBook { osis: "2Chr", chapters: 36 },
    VersificationBook { osis: "Ezra", chapters: 10 }, VersificationBook { osis: "Neh", chapters: 13 },
    VersificationBook { osis: "Esth", chapters: 10 }, VersificationBook { osis: "Job", chapters: 42 },
    VersificationBook { osis: "Ps", chapters: 150 }, VersificationBook { osis: "Prov", chapters: 31 },
    VersificationBook { osis: "Eccl", chapters: 12 }, VersificationBook { osis: "Song", chapters: 8 },
    VersificationBook { osis: "Isa", chapters: 66 }, VersificationBook { osis: "Jer", chapters: 52 },
    VersificationBook { osis: "Lam", chapters: 5 }, VersificationBook { osis: "Ezek", chapters: 48 },
    VersificationBook { osis: "Dan", chapters: 12 }, VersificationBook { osis: "Hos", chapters: 14 },
    VersificationBook { osis: "Joel", chapters: 3 }, VersificationBook { osis: "Amos", chapters: 9 },
    VersificationBook { osis: "Obad", chapters: 1 }, VersificationBook { osis: "Jonah", chapters: 4 },
    VersificationBook { osis: "Mic", chapters: 7 }, VersificationBook { osis: "Nah", chapters: 3 },
    VersificationBook { osis: "Hab", chapters: 3 }, VersificationBook { osis: "Zeph", chapters: 3 },
    VersificationBook { osis: "Hag", chapters: 2 }, VersificationBook { osis: "Zech", chapters: 14 },
    VersificationBook { osis: "Mal", chapters: 4 },
];

static NT_KJV: &[VersificationBook] = &[
    VersificationBook { osis: "Matt", chapters: 28 }, VersificationBook { osis: "Mark", chapters: 16 },
    VersificationBook { osis: "Luke", chapters: 24 }, VersificationBook { osis: "John", chapters: 21 },
    VersificationBook { osis: "Acts", chapters: 28 }, VersificationBook { osis: "Rom", chapters: 16 },
    VersificationBook { osis: "1Cor", chapters: 16 }, VersificationBook { osis: "2Cor", chapters: 13 },
    VersificationBook { osis: "Gal", chapters: 6 }, VersificationBook { osis: "Eph", chapters: 6 },
    VersificationBook { osis: "Phil", chapters: 4 }, VersificationBook { osis: "Col", chapters: 4 },
    VersificationBook { osis: "1Thess", chapters: 5 }, VersificationBook { osis: "2Thess", chapters: 3 },
    VersificationBook { osis: "1Tim", chapters: 6 }, VersificationBook { osis: "2Tim", chapters: 4 },
    VersificationBook { osis: "Titus", chapters: 3 }, VersificationBook { osis: "Phlm", chapters: 1 },
    VersificationBook { osis: "Heb", chapters: 13 }, VersificationBook { osis: "Jas", chapters: 5 },
    VersificationBook { osis: "1Pet", chapters: 5 }, VersificationBook { osis: "2Pet", chapters: 3 },
    VersificationBook { osis: "1John", chapters: 5 }, VersificationBook { osis: "2John", chapters: 1 },
    VersificationBook { osis: "3John", chapters: 1 }, VersificationBook { osis: "Jude", chapters: 1 },
    VersificationBook { osis: "Rev", chapters: 22 },
];

static NT_EMPTY: &[VersificationBook] = &[
];

static OT_KJVA: &[VersificationBook] = &[
    VersificationBook { osis: "Gen", chapters: 50 }, VersificationBook { osis: "Exod", chapters: 40 },
    VersificationBook { osis: "Lev", chapters: 27 }, VersificationBook { osis: "Num", chapters: 36 },
    VersificationBook { osis: "Deut", chapters: 34 }, VersificationBook { osis: "Josh", chapters: 24 },
    VersificationBook { osis: "Judg", chapters: 21 }, VersificationBook { osis: "Ruth", chapters: 4 },
    VersificationBook { osis: "1Sam", chapters: 31 }, VersificationBook { osis: "2Sam", chapters: 24 },
    VersificationBook { osis: "1Kgs", chapters: 22 }, VersificationBook { osis: "2Kgs", chapters: 25 },
    VersificationBook { osis: "1Chr", chapters: 29 }, VersificationBook { osis: "2Chr", chapters: 36 },
    VersificationBook { osis: "Ezra", chapters: 10 }, VersificationBook { osis: "Neh", chapters: 13 },
    VersificationBook { osis: "Esth", chapters: 10 }, VersificationBook { osis: "Job", chapters: 42 },
    VersificationBook { osis: "Ps", chapters: 150 }, VersificationBook { osis: "Prov", chapters: 31 },
    VersificationBook { osis: "Eccl", chapters: 12 }, VersificationBook { osis: "Song", chapters: 8 },
    VersificationBook { osis: "Isa", chapters: 66 }, VersificationBook { osis: "Jer", chapters: 52 },
    VersificationBook { osis: "Lam", chapters: 5 }, VersificationBook { osis: "Ezek", chapters: 48 },
    VersificationBook { osis: "Dan", chapters: 12 }, VersificationBook { osis: "Hos", chapters: 14 },
    VersificationBook { osis: "Joel", chapters: 3 }, VersificationBook { osis: "Amos", chapters: 9 },
    VersificationBook { osis: "Obad", chapters: 1 }, VersificationBook { osis: "Jonah", chapters: 4 },
    VersificationBook { osis: "Mic", chapters: 7 }, VersificationBook { osis: "Nah", chapters: 3 },
    VersificationBook { osis: "Hab", chapters: 3 }, VersificationBook { osis: "Zeph", chapters: 3 },
    VersificationBook { osis: "Hag", chapters: 2 }, VersificationBook { osis: "Zech", chapters: 14 },
    VersificationBook { osis: "Mal", chapters: 4 }, VersificationBook { osis: "1Esd", chapters: 9 },
    VersificationBook { osis: "2Esd", chapters: 16 }, VersificationBook { osis: "Tob", chapters: 14 },
    VersificationBook { osis: "Jdt", chapters: 16 }, VersificationBook { osis: "AddEsth", chapters: 16 },
    VersificationBook { osis: "Wis", chapters: 19 }, VersificationBook { osis: "Sir", chapters: 51 },
    VersificationBook { osis: "Bar", chapters: 6 }, VersificationBook { osis: "PrAzar", chapters: 1 },
    VersificationBook { osis: "Sus", chapters: 1 }, VersificationBook { osis: "Bel", chapters: 1 },
    VersificationBook { osis: "PrMan", chapters: 1 }, VersificationBook { osis: "1Macc", chapters: 16 },
    VersificationBook { osis: "2Macc", chapters: 15 },
];

static OT_NRSVA: &[VersificationBook] = &[
    VersificationBook { osis: "Gen", chapters: 50 }, VersificationBook { osis: "Exod", chapters: 40 },
    VersificationBook { osis: "Lev", chapters: 27 }, VersificationBook { osis: "Num", chapters: 36 },
    VersificationBook { osis: "Deut", chapters: 34 }, VersificationBook { osis: "Josh", chapters: 24 },
    VersificationBook { osis: "Judg", chapters: 21 }, VersificationBook { osis: "Ruth", chapters: 4 },
    VersificationBook { osis: "1Sam", chapters: 31 }, VersificationBook { osis: "2Sam", chapters: 24 },
    VersificationBook { osis: "1Kgs", chapters: 22 }, VersificationBook { osis: "2Kgs", chapters: 25 },
    VersificationBook { osis: "1Chr", chapters: 29 }, VersificationBook { osis: "2Chr", chapters: 36 },
    VersificationBook { osis: "Ezra", chapters: 10 }, VersificationBook { osis: "Neh", chapters: 13 },
    VersificationBook { osis: "Esth", chapters: 10 }, VersificationBook { osis: "Job", chapters: 42 },
    VersificationBook { osis: "Ps", chapters: 150 }, VersificationBook { osis: "Prov", chapters: 31 },
    VersificationBook { osis: "Eccl", chapters: 12 }, VersificationBook { osis: "Song", chapters: 8 },
    VersificationBook { osis: "Isa", chapters: 66 }, VersificationBook { osis: "Jer", chapters: 52 },
    VersificationBook { osis: "Lam", chapters: 5 }, VersificationBook { osis: "Ezek", chapters: 48 },
    VersificationBook { osis: "Dan", chapters: 12 }, VersificationBook { osis: "Hos", chapters: 14 },
    VersificationBook { osis: "Joel", chapters: 3 }, VersificationBook { osis: "Amos", chapters: 9 },
    VersificationBook { osis: "Obad", chapters: 1 }, VersificationBook { osis: "Jonah", chapters: 4 },
    VersificationBook { osis: "Mic", chapters: 7 }, VersificationBook { osis: "Nah", chapters: 3 },
    VersificationBook { osis: "Hab", chapters: 3 }, VersificationBook { osis: "Zeph", chapters: 3 },
    VersificationBook { osis: "Hag", chapters: 2 }, VersificationBook { osis: "Zech", chapters: 14 },
    VersificationBook { osis: "Mal", chapters: 4 }, VersificationBook { osis: "Tob", chapters: 14 },
    VersificationBook { osis: "Jdt", chapters: 16 }, VersificationBook { osis: "EsthGr", chapters: 16 },
    VersificationBook { osis: "Wis", chapters: 19 }, VersificationBook { osis: "Sir", chapters: 51 },
    VersificationBook { osis: "Bar", chapters: 6 }, VersificationBook { osis: "PrAzar", chapters: 1 },
    VersificationBook { osis: "Sus", chapters: 1 }, VersificationBook { osis: "Bel", chapters: 1 },
    VersificationBook { osis: "1Macc", chapters: 16 }, VersificationBook { osis: "2Macc", chapters: 15 },
    VersificationBook { osis: "1Esd", chapters: 9 }, VersificationBook { osis: "PrMan", chapters: 1 },
    VersificationBook { osis: "AddPs", chapters: 1 }, VersificationBook { osis: "3Macc", chapters: 7 },
    VersificationBook { osis: "2Esd", chapters: 16 }, VersificationBook { osis: "4Macc", chapters: 18 },
];

static OT_CATHOLIC: &[VersificationBook] = &[
    VersificationBook { osis: "Gen", chapters: 50 }, VersificationBook { osis: "Exod", chapters: 40 },
    VersificationBook { osis: "Lev", chapters: 27 }, VersificationBook { osis: "Num", chapters: 36 },
    VersificationBook { osis: "Deut", chapters: 34 }, VersificationBook { osis: "Josh", chapters: 24 },
    VersificationBook { osis: "Judg", chapters: 21 }, VersificationBook { osis: "Ruth", chapters: 4 },
    VersificationBook { osis: "1Sam", chapters: 31 }, VersificationBook { osis: "2Sam", chapters: 24 },
    VersificationBook { osis: "1Kgs", chapters: 22 }, VersificationBook { osis: "2Kgs", chapters: 25 },
    VersificationBook { osis: "1Chr", chapters: 29 }, VersificationBook { osis: "2Chr", chapters: 36 },
    VersificationBook { osis: "Ezra", chapters: 10 }, VersificationBook { osis: "Neh", chapters: 13 },
    VersificationBook { osis: "Tob", chapters: 14 }, VersificationBook { osis: "Jdt", chapters: 16 },
    VersificationBook { osis: "Esth", chapters: 10 }, VersificationBook { osis: "1Macc", chapters: 16 },
    VersificationBook { osis: "2Macc", chapters: 15 }, VersificationBook { osis: "Job", chapters: 42 },
    VersificationBook { osis: "Ps", chapters: 150 }, VersificationBook { osis: "Prov", chapters: 31 },
    VersificationBook { osis: "Eccl", chapters: 12 }, VersificationBook { osis: "Song", chapters: 8 },
    VersificationBook { osis: "Wis", chapters: 19 }, VersificationBook { osis: "Sir", chapters: 51 },
    VersificationBook { osis: "Isa", chapters: 66 }, VersificationBook { osis: "Jer", chapters: 52 },
    VersificationBook { osis: "Lam", chapters: 5 }, VersificationBook { osis: "Bar", chapters: 6 },
    VersificationBook { osis: "Ezek", chapters: 48 }, VersificationBook { osis: "Dan", chapters: 14 },
    VersificationBook { osis: "Hos", chapters: 14 }, VersificationBook { osis: "Joel", chapters: 4 },
    VersificationBook { osis: "Amos", chapters: 9 }, VersificationBook { osis: "Obad", chapters: 1 },
    VersificationBook { osis: "Jonah", chapters: 4 }, VersificationBook { osis: "Mic", chapters: 7 },
    VersificationBook { osis: "Nah", chapters: 3 }, VersificationBook { osis: "Hab", chapters: 3 },
    VersificationBook { osis: "Zeph", chapters: 3 }, VersificationBook { osis: "Hag", chapters: 2 },
    VersificationBook { osis: "Zech", chapters: 14 }, VersificationBook { osis: "Mal", chapters: 3 },
];

static OT_CATHOLIC2: &[VersificationBook] = &[
    VersificationBook { osis: "Gen", chapters: 50 }, VersificationBook { osis: "Exod", chapters: 40 },
    VersificationBook { osis: "Lev", chapters: 27 }, VersificationBook { osis: "Num", chapters: 36 },
    VersificationBook { osis: "Deut", chapters: 34 }, VersificationBook { osis: "Josh", chapters: 24 },
    VersificationBook { osis: "Judg", chapters: 21 }, VersificationBook { osis: "Ruth", chapters: 4 },
    VersificationBook { osis: "1Sam", chapters: 31 }, VersificationBook { osis: "2Sam", chapters: 24 },
    VersificationBook { osis: "1Kgs", chapters: 22 }, VersificationBook { osis: "2Kgs", chapters: 25 },
    VersificationBook { osis: "1Chr", chapters: 29 }, VersificationBook { osis: "2Chr", chapters: 36 },
    VersificationBook { osis: "Ezra", chapters: 10 }, VersificationBook { osis: "Neh", chapters: 13 },
    VersificationBook { osis: "Tob", chapters: 14 }, VersificationBook { osis: "Jdt", chapters: 16 },
    VersificationBook { osis: "Esth", chapters: 16 }, VersificationBook { osis: "1Macc", chapters: 16 },
    VersificationBook { osis: "2Macc", chapters: 15 }, VersificationBook { osis: "Job", chapters: 42 },
    VersificationBook { osis: "Ps", chapters: 150 }, VersificationBook { osis: "Prov", chapters: 31 },
    VersificationBook { osis: "Eccl", chapters: 12 }, VersificationBook { osis: "Song", chapters: 8 },
    VersificationBook { osis: "Wis", chapters: 19 }, VersificationBook { osis: "Sir", chapters: 51 },
    VersificationBook { osis: "Isa", chapters: 66 }, VersificationBook { osis: "Jer", chapters: 52 },
    VersificationBook { osis: "Lam", chapters: 5 }, VersificationBook { osis: "Bar", chapters: 6 },
    VersificationBook { osis: "Ezek", chapters: 48 }, VersificationBook { osis: "Dan", chapters: 14 },
    VersificationBook { osis: "Hos", chapters: 14 }, VersificationBook { osis: "Joel", chapters: 4 },
    VersificationBook { osis: "Amos", chapters: 9 }, VersificationBook { osis: "Obad", chapters: 1 },
    VersificationBook { osis: "Jonah", chapters: 4 }, VersificationBook { osis: "Mic", chapters: 7 },
    VersificationBook { osis: "Nah", chapters: 3 }, VersificationBook { osis: "Hab", chapters: 3 },
    VersificationBook { osis: "Zeph", chapters: 3 }, VersificationBook { osis: "Hag", chapters: 2 },
    VersificationBook { osis: "Zech", chapters: 14 }, VersificationBook { osis: "Mal", chapters: 3 },
];

static OT_VULG: &[VersificationBook] = &[
    VersificationBook { osis: "Gen", chapters: 50 }, VersificationBook { osis: "Exod", chapters: 40 },
    VersificationBook { osis: "Lev", chapters: 27 }, VersificationBook { osis: "Num", chapters: 36 },
    VersificationBook { osis: "Deut", chapters: 34 }, VersificationBook { osis: "Josh", chapters: 24 },
    VersificationBook { osis: "Judg", chapters: 21 }, VersificationBook { osis: "Ruth", chapters: 4 },
    VersificationBook { osis: "1Sam", chapters: 31 }, VersificationBook { osis: "2Sam", chapters: 24 },
    VersificationBook { osis: "1Kgs", chapters: 22 }, VersificationBook { osis: "2Kgs", chapters: 25 },
    VersificationBook { osis: "1Chr", chapters: 29 }, VersificationBook { osis: "2Chr", chapters: 36 },
    VersificationBook { osis: "Ezra", chapters: 10 }, VersificationBook { osis: "Neh", chapters: 13 },
    VersificationBook { osis: "Tob", chapters: 14 }, VersificationBook { osis: "Jdt", chapters: 16 },
    VersificationBook { osis: "Esth", chapters: 16 }, VersificationBook { osis: "Job", chapters: 42 },
    VersificationBook { osis: "Ps", chapters: 150 }, VersificationBook { osis: "Prov", chapters: 31 },
    VersificationBook { osis: "Eccl", chapters: 12 }, VersificationBook { osis: "Song", chapters: 8 },
    VersificationBook { osis: "Wis", chapters: 19 }, VersificationBook { osis: "Sir", chapters: 51 },
    VersificationBook { osis: "Isa", chapters: 66 }, VersificationBook { osis: "Jer", chapters: 52 },
    VersificationBook { osis: "Lam", chapters: 5 }, VersificationBook { osis: "Bar", chapters: 6 },
    VersificationBook { osis: "Ezek", chapters: 48 }, VersificationBook { osis: "Dan", chapters: 14 },
    VersificationBook { osis: "Hos", chapters: 14 }, VersificationBook { osis: "Joel", chapters: 3 },
    VersificationBook { osis: "Amos", chapters: 9 }, VersificationBook { osis: "Obad", chapters: 1 },
    VersificationBook { osis: "Jonah", chapters: 4 }, VersificationBook { osis: "Mic", chapters: 7 },
    VersificationBook { osis: "Nah", chapters: 3 }, VersificationBook { osis: "Hab", chapters: 3 },
    VersificationBook { osis: "Zeph", chapters: 3 }, VersificationBook { osis: "Hag", chapters: 2 },
    VersificationBook { osis: "Zech", chapters: 14 }, VersificationBook { osis: "Mal", chapters: 4 },
    VersificationBook { osis: "1Macc", chapters: 16 }, VersificationBook { osis: "2Macc", chapters: 15 },
];

static NT_VULG: &[VersificationBook] = &[
    VersificationBook { osis: "Matt", chapters: 28 }, VersificationBook { osis: "Mark", chapters: 16 },
    VersificationBook { osis: "Luke", chapters: 24 }, VersificationBook { osis: "John", chapters: 21 },
    VersificationBook { osis: "Acts", chapters: 28 }, VersificationBook { osis: "Rom", chapters: 16 },
    VersificationBook { osis: "1Cor", chapters: 16 }, VersificationBook { osis: "2Cor", chapters: 13 },
    VersificationBook { osis: "Gal", chapters: 6 }, VersificationBook { osis: "Eph", chapters: 6 },
    VersificationBook { osis: "Phil", chapters: 4 }, VersificationBook { osis: "Col", chapters: 4 },
    VersificationBook { osis: "1Thess", chapters: 5 }, VersificationBook { osis: "2Thess", chapters: 3 },
    VersificationBook { osis: "1Tim", chapters: 6 }, VersificationBook { osis: "2Tim", chapters: 4 },
    VersificationBook { osis: "Titus", chapters: 3 }, VersificationBook { osis: "Phlm", chapters: 1 },
    VersificationBook { osis: "Heb", chapters: 13 }, VersificationBook { osis: "Jas", chapters: 5 },
    VersificationBook { osis: "1Pet", chapters: 5 }, VersificationBook { osis: "2Pet", chapters: 3 },
    VersificationBook { osis: "1John", chapters: 5 }, VersificationBook { osis: "2John", chapters: 1 },
    VersificationBook { osis: "3John", chapters: 1 }, VersificationBook { osis: "Jude", chapters: 1 },
    VersificationBook { osis: "Rev", chapters: 22 }, VersificationBook { osis: "PrMan", chapters: 1 },
    VersificationBook { osis: "1Esd", chapters: 9 }, VersificationBook { osis: "2Esd", chapters: 16 },
    VersificationBook { osis: "AddPs", chapters: 1 }, VersificationBook { osis: "EpLao", chapters: 1 },
];

static OT_LXX: &[VersificationBook] = &[
    VersificationBook { osis: "Gen", chapters: 50 }, VersificationBook { osis: "Exod", chapters: 40 },
    VersificationBook { osis: "Lev", chapters: 27 }, VersificationBook { osis: "Num", chapters: 36 },
    VersificationBook { osis: "Deut", chapters: 34 }, VersificationBook { osis: "Josh", chapters: 24 },
    VersificationBook { osis: "Judg", chapters: 21 }, VersificationBook { osis: "Ruth", chapters: 4 },
    VersificationBook { osis: "1Sam", chapters: 31 }, VersificationBook { osis: "2Sam", chapters: 24 },
    VersificationBook { osis: "1Kgs", chapters: 22 }, VersificationBook { osis: "2Kgs", chapters: 25 },
    VersificationBook { osis: "1Chr", chapters: 29 }, VersificationBook { osis: "2Chr", chapters: 36 },
    VersificationBook { osis: "1Esd", chapters: 9 }, VersificationBook { osis: "Ezra", chapters: 10 },
    VersificationBook { osis: "Neh", chapters: 13 }, VersificationBook { osis: "Esth", chapters: 16 },
    VersificationBook { osis: "Jdt", chapters: 16 }, VersificationBook { osis: "Tob", chapters: 14 },
    VersificationBook { osis: "1Macc", chapters: 16 }, VersificationBook { osis: "2Macc", chapters: 15 },
    VersificationBook { osis: "3Macc", chapters: 7 }, VersificationBook { osis: "4Macc", chapters: 18 },
    VersificationBook { osis: "Ps", chapters: 151 }, VersificationBook { osis: "PrMan", chapters: 1 },
    VersificationBook { osis: "Prov", chapters: 31 }, VersificationBook { osis: "Eccl", chapters: 12 },
    VersificationBook { osis: "Song", chapters: 8 }, VersificationBook { osis: "Job", chapters: 42 },
    VersificationBook { osis: "Wis", chapters: 19 }, VersificationBook { osis: "Sir", chapters: 51 },
    VersificationBook { osis: "PssSol", chapters: 18 }, VersificationBook { osis: "Hos", chapters: 14 },
    VersificationBook { osis: "Amos", chapters: 9 }, VersificationBook { osis: "Mic", chapters: 7 },
    VersificationBook { osis: "Joel", chapters: 4 }, VersificationBook { osis: "Obad", chapters: 1 },
    VersificationBook { osis: "Jonah", chapters: 4 }, VersificationBook { osis: "Nah", chapters: 3 },
    VersificationBook { osis: "Hab", chapters: 3 }, VersificationBook { osis: "Zeph", chapters: 3 },
    VersificationBook { osis: "Hag", chapters: 2 }, VersificationBook { osis: "Zech", chapters: 14 },
    VersificationBook { osis: "Mal", chapters: 4 }, VersificationBook { osis: "Isa", chapters: 66 },
    VersificationBook { osis: "Jer", chapters: 52 }, VersificationBook { osis: "Bar", chapters: 5 },
    VersificationBook { osis: "Lam", chapters: 5 }, VersificationBook { osis: "EpJer", chapters: 1 },
    VersificationBook { osis: "Ezek", chapters: 48 }, VersificationBook { osis: "PrAzar", chapters: 1 },
    VersificationBook { osis: "Sus", chapters: 1 }, VersificationBook { osis: "Dan", chapters: 12 },
    VersificationBook { osis: "Bel", chapters: 1 }, VersificationBook { osis: "1En", chapters: 108 },
    VersificationBook { osis: "Odes", chapters: 14 }, VersificationBook { osis: "FVD", chapters: 1 },
];

static OT_ORTHODOX: &[VersificationBook] = &[
    VersificationBook { osis: "Gen", chapters: 50 }, VersificationBook { osis: "Exod", chapters: 40 },
    VersificationBook { osis: "Lev", chapters: 27 }, VersificationBook { osis: "Num", chapters: 36 },
    VersificationBook { osis: "Deut", chapters: 34 }, VersificationBook { osis: "Josh", chapters: 24 },
    VersificationBook { osis: "Judg", chapters: 21 }, VersificationBook { osis: "Ruth", chapters: 4 },
    VersificationBook { osis: "1Sam", chapters: 31 }, VersificationBook { osis: "2Sam", chapters: 24 },
    VersificationBook { osis: "1Kgs", chapters: 22 }, VersificationBook { osis: "2Kgs", chapters: 25 },
    VersificationBook { osis: "1Chr", chapters: 29 }, VersificationBook { osis: "2Chr", chapters: 36 },
    VersificationBook { osis: "1Esd", chapters: 9 }, VersificationBook { osis: "Ezra", chapters: 10 },
    VersificationBook { osis: "Neh", chapters: 13 }, VersificationBook { osis: "Tob", chapters: 14 },
    VersificationBook { osis: "Jdt", chapters: 16 }, VersificationBook { osis: "Esth", chapters: 16 },
    VersificationBook { osis: "1Macc", chapters: 16 }, VersificationBook { osis: "2Macc", chapters: 15 },
    VersificationBook { osis: "3Macc", chapters: 7 }, VersificationBook { osis: "Ps", chapters: 151 },
    VersificationBook { osis: "PrMan", chapters: 1 }, VersificationBook { osis: "Job", chapters: 42 },
    VersificationBook { osis: "Prov", chapters: 31 }, VersificationBook { osis: "Eccl", chapters: 12 },
    VersificationBook { osis: "Song", chapters: 8 }, VersificationBook { osis: "Wis", chapters: 19 },
    VersificationBook { osis: "Sir", chapters: 51 }, VersificationBook { osis: "Hos", chapters: 14 },
    VersificationBook { osis: "Amos", chapters: 9 }, VersificationBook { osis: "Mic", chapters: 7 },
    VersificationBook { osis: "Joel", chapters: 4 }, VersificationBook { osis: "Obad", chapters: 1 },
    VersificationBook { osis: "Jonah", chapters: 4 }, VersificationBook { osis: "Nah", chapters: 3 },
    VersificationBook { osis: "Hab", chapters: 3 }, VersificationBook { osis: "Zeph", chapters: 3 },
    VersificationBook { osis: "Hag", chapters: 2 }, VersificationBook { osis: "Zech", chapters: 14 },
    VersificationBook { osis: "Mal", chapters: 4 }, VersificationBook { osis: "Isa", chapters: 66 },
    VersificationBook { osis: "Jer", chapters: 52 }, VersificationBook { osis: "Bar", chapters: 5 },
    VersificationBook { osis: "Lam", chapters: 5 }, VersificationBook { osis: "EpJer", chapters: 1 },
    VersificationBook { osis: "Ezek", chapters: 48 }, VersificationBook { osis: "Sus", chapters: 1 },
    VersificationBook { osis: "Dan", chapters: 12 }, VersificationBook { osis: "Bel", chapters: 1 },
    VersificationBook { osis: "4Macc", chapters: 18 },
];

static OT_SYNODAL: &[VersificationBook] = &[
    VersificationBook { osis: "Gen", chapters: 50 }, VersificationBook { osis: "Exod", chapters: 40 },
    VersificationBook { osis: "Lev", chapters: 27 }, VersificationBook { osis: "Num", chapters: 36 },
    VersificationBook { osis: "Deut", chapters: 34 }, VersificationBook { osis: "Josh", chapters: 24 },
    VersificationBook { osis: "Judg", chapters: 21 }, VersificationBook { osis: "Ruth", chapters: 4 },
    VersificationBook { osis: "1Sam", chapters: 31 }, VersificationBook { osis: "2Sam", chapters: 24 },
    VersificationBook { osis: "1Kgs", chapters: 22 }, VersificationBook { osis: "2Kgs", chapters: 25 },
    VersificationBook { osis: "1Chr", chapters: 29 }, VersificationBook { osis: "2Chr", chapters: 36 },
    VersificationBook { osis: "PrMan", chapters: 1 }, VersificationBook { osis: "Ezra", chapters: 10 },
    VersificationBook { osis: "Neh", chapters: 13 }, VersificationBook { osis: "1Esd", chapters: 9 },
    VersificationBook { osis: "Tob", chapters: 14 }, VersificationBook { osis: "Jdt", chapters: 16 },
    VersificationBook { osis: "Esth", chapters: 10 }, VersificationBook { osis: "Job", chapters: 42 },
    VersificationBook { osis: "Ps", chapters: 151 }, VersificationBook { osis: "Prov", chapters: 31 },
    VersificationBook { osis: "Eccl", chapters: 12 }, VersificationBook { osis: "Song", chapters: 8 },
    VersificationBook { osis: "Wis", chapters: 19 }, VersificationBook { osis: "Sir", chapters: 51 },
    VersificationBook { osis: "Isa", chapters: 66 }, VersificationBook { osis: "Jer", chapters: 52 },
    VersificationBook { osis: "Lam", chapters: 5 }, VersificationBook { osis: "EpJer", chapters: 1 },
    VersificationBook { osis: "Bar", chapters: 5 }, VersificationBook { osis: "Ezek", chapters: 48 },
    VersificationBook { osis: "Dan", chapters: 14 }, VersificationBook { osis: "Hos", chapters: 14 },
    VersificationBook { osis: "Joel", chapters: 3 }, VersificationBook { osis: "Amos", chapters: 9 },
    VersificationBook { osis: "Obad", chapters: 1 }, VersificationBook { osis: "Jonah", chapters: 4 },
    VersificationBook { osis: "Mic", chapters: 7 }, VersificationBook { osis: "Nah", chapters: 3 },
    VersificationBook { osis: "Hab", chapters: 3 }, VersificationBook { osis: "Zeph", chapters: 3 },
    VersificationBook { osis: "Hag", chapters: 2 }, VersificationBook { osis: "Zech", chapters: 14 },
    VersificationBook { osis: "Mal", chapters: 4 }, VersificationBook { osis: "1Macc", chapters: 16 },
    VersificationBook { osis: "2Macc", chapters: 15 }, VersificationBook { osis: "3Macc", chapters: 7 },
    VersificationBook { osis: "2Esd", chapters: 16 },
];

static NT_SYNODAL: &[VersificationBook] = &[
    VersificationBook { osis: "Matt", chapters: 28 }, VersificationBook { osis: "Mark", chapters: 16 },
    VersificationBook { osis: "Luke", chapters: 24 }, VersificationBook { osis: "John", chapters: 21 },
    VersificationBook { osis: "Acts", chapters: 28 }, VersificationBook { osis: "Jas", chapters: 5 },
    VersificationBook { osis: "1Pet", chapters: 5 }, VersificationBook { osis: "2Pet", chapters: 3 },
    VersificationBook { osis: "1John", chapters: 5 }, VersificationBook { osis: "2John", chapters: 1 },
    VersificationBook { osis: "3John", chapters: 1 }, VersificationBook { osis: "Jude", chapters: 1 },
    VersificationBook { osis: "Rom", chapters: 16 }, VersificationBook { osis: "1Cor", chapters: 16 },
    VersificationBook { osis: "2Cor", chapters: 13 }, VersificationBook { osis: "Gal", chapters: 6 },
    VersificationBook { osis: "Eph", chapters: 6 }, VersificationBook { osis: "Phil", chapters: 4 },
    VersificationBook { osis: "Col", chapters: 4 }, VersificationBook { osis: "1Thess", chapters: 5 },
    VersificationBook { osis: "2Thess", chapters: 3 }, VersificationBook { osis: "1Tim", chapters: 6 },
    VersificationBook { osis: "2Tim", chapters: 4 }, VersificationBook { osis: "Titus", chapters: 3 },
    VersificationBook { osis: "Phlm", chapters: 1 }, VersificationBook { osis: "Heb", chapters: 13 },
    VersificationBook { osis: "Rev", chapters: 22 },
];

static OT_LUTHER: &[VersificationBook] = &[
    VersificationBook { osis: "Gen", chapters: 50 }, VersificationBook { osis: "Exod", chapters: 40 },
    VersificationBook { osis: "Lev", chapters: 27 }, VersificationBook { osis: "Num", chapters: 36 },
    VersificationBook { osis: "Deut", chapters: 34 }, VersificationBook { osis: "Josh", chapters: 24 },
    VersificationBook { osis: "Judg", chapters: 21 }, VersificationBook { osis: "Ruth", chapters: 4 },
    VersificationBook { osis: "1Sam", chapters: 31 }, VersificationBook { osis: "2Sam", chapters: 24 },
    VersificationBook { osis: "1Kgs", chapters: 22 }, VersificationBook { osis: "2Kgs", chapters: 25 },
    VersificationBook { osis: "1Chr", chapters: 29 }, VersificationBook { osis: "2Chr", chapters: 36 },
    VersificationBook { osis: "Ezra", chapters: 10 }, VersificationBook { osis: "Neh", chapters: 13 },
    VersificationBook { osis: "Esth", chapters: 10 }, VersificationBook { osis: "Job", chapters: 42 },
    VersificationBook { osis: "Ps", chapters: 150 }, VersificationBook { osis: "Prov", chapters: 31 },
    VersificationBook { osis: "Eccl", chapters: 12 }, VersificationBook { osis: "Song", chapters: 8 },
    VersificationBook { osis: "Isa", chapters: 66 }, VersificationBook { osis: "Jer", chapters: 52 },
    VersificationBook { osis: "Lam", chapters: 5 }, VersificationBook { osis: "Ezek", chapters: 48 },
    VersificationBook { osis: "Dan", chapters: 12 }, VersificationBook { osis: "Hos", chapters: 14 },
    VersificationBook { osis: "Joel", chapters: 4 }, VersificationBook { osis: "Amos", chapters: 9 },
    VersificationBook { osis: "Obad", chapters: 1 }, VersificationBook { osis: "Jonah", chapters: 4 },
    VersificationBook { osis: "Mic", chapters: 7 }, VersificationBook { osis: "Nah", chapters: 3 },
    VersificationBook { osis: "Hab", chapters: 3 }, VersificationBook { osis: "Zeph", chapters: 3 },
    VersificationBook { osis: "Hag", chapters: 2 }, VersificationBook { osis: "Zech", chapters: 14 },
    VersificationBook { osis: "Mal", chapters: 3 }, VersificationBook { osis: "Jdt", chapters: 16 },
    VersificationBook { osis: "Wis", chapters: 19 }, VersificationBook { osis: "Tob", chapters: 14 },
    VersificationBook { osis: "Sir", chapters: 51 }, VersificationBook { osis: "Bar", chapters: 6 },
    VersificationBook { osis: "1Macc", chapters: 16 }, VersificationBook { osis: "2Macc", chapters: 15 },
    VersificationBook { osis: "AddEsth", chapters: 7 },
    VersificationBook { osis: "AddDan", chapters: 3 }, VersificationBook { osis: "PrMan", chapters: 1 },
];

static NT_LUTHER: &[VersificationBook] = &[
    VersificationBook { osis: "Matt", chapters: 28 }, VersificationBook { osis: "Mark", chapters: 16 },
    VersificationBook { osis: "Luke", chapters: 24 }, VersificationBook { osis: "John", chapters: 21 },
    VersificationBook { osis: "Acts", chapters: 28 }, VersificationBook { osis: "Rom", chapters: 16 },
    VersificationBook { osis: "1Cor", chapters: 16 }, VersificationBook { osis: "2Cor", chapters: 13 },
    VersificationBook { osis: "Gal", chapters: 6 }, VersificationBook { osis: "Eph", chapters: 6 },
    VersificationBook { osis: "Phil", chapters: 4 }, VersificationBook { osis: "Col", chapters: 4 },
    VersificationBook { osis: "1Thess", chapters: 5 }, VersificationBook { osis: "2Thess", chapters: 3 },
    VersificationBook { osis: "1Tim", chapters: 6 }, VersificationBook { osis: "2Tim", chapters: 4 },
    VersificationBook { osis: "Titus", chapters: 3 }, VersificationBook { osis: "Phlm", chapters: 1 },
    VersificationBook { osis: "1Pet", chapters: 5 }, VersificationBook { osis: "2Pet", chapters: 3 },
    VersificationBook { osis: "1John", chapters: 5 }, VersificationBook { osis: "2John", chapters: 1 },
    VersificationBook { osis: "3John", chapters: 1 }, VersificationBook { osis: "Heb", chapters: 13 },
    VersificationBook { osis: "Jas", chapters: 5 }, VersificationBook { osis: "Jude", chapters: 1 },
    VersificationBook { osis: "Rev", chapters: 22 },
];

static OT_GERMAN: &[VersificationBook] = &[
    VersificationBook { osis: "Gen", chapters: 50 }, VersificationBook { osis: "Exod", chapters: 40 },
    VersificationBook { osis: "Lev", chapters: 27 }, VersificationBook { osis: "Num", chapters: 36 },
    VersificationBook { osis: "Deut", chapters: 34 }, VersificationBook { osis: "Josh", chapters: 24 },
    VersificationBook { osis: "Judg", chapters: 21 }, VersificationBook { osis: "Ruth", chapters: 4 },
    VersificationBook { osis: "1Sam", chapters: 31 }, VersificationBook { osis: "2Sam", chapters: 24 },
    VersificationBook { osis: "1Kgs", chapters: 22 }, VersificationBook { osis: "2Kgs", chapters: 25 },
    VersificationBook { osis: "1Chr", chapters: 29 }, VersificationBook { osis: "2Chr", chapters: 36 },
    VersificationBook { osis: "Ezra", chapters: 10 }, VersificationBook { osis: "Neh", chapters: 13 },
    VersificationBook { osis: "Esth", chapters: 10 }, VersificationBook { osis: "Job", chapters: 42 },
    VersificationBook { osis: "Ps", chapters: 150 }, VersificationBook { osis: "Prov", chapters: 31 },
    VersificationBook { osis: "Eccl", chapters: 12 }, VersificationBook { osis: "Song", chapters: 8 },
    VersificationBook { osis: "Isa", chapters: 66 }, VersificationBook { osis: "Jer", chapters: 52 },
    VersificationBook { osis: "Lam", chapters: 5 }, VersificationBook { osis: "Ezek", chapters: 48 },
    VersificationBook { osis: "Dan", chapters: 12 }, VersificationBook { osis: "Hos", chapters: 14 },
    VersificationBook { osis: "Joel", chapters: 4 }, VersificationBook { osis: "Amos", chapters: 9 },
    VersificationBook { osis: "Obad", chapters: 1 }, VersificationBook { osis: "Jonah", chapters: 4 },
    VersificationBook { osis: "Mic", chapters: 7 }, VersificationBook { osis: "Nah", chapters: 3 },
    VersificationBook { osis: "Hab", chapters: 3 }, VersificationBook { osis: "Zeph", chapters: 3 },
    VersificationBook { osis: "Hag", chapters: 2 }, VersificationBook { osis: "Zech", chapters: 14 },
    VersificationBook { osis: "Mal", chapters: 3 },
];

static OT_LENINGRAD: &[VersificationBook] = &[
    VersificationBook { osis: "Gen", chapters: 50 }, VersificationBook { osis: "Exod", chapters: 40 },
    VersificationBook { osis: "Lev", chapters: 27 }, VersificationBook { osis: "Num", chapters: 36 },
    VersificationBook { osis: "Deut", chapters: 34 }, VersificationBook { osis: "Josh", chapters: 24 },
    VersificationBook { osis: "Judg", chapters: 21 }, VersificationBook { osis: "1Sam", chapters: 31 },
    VersificationBook { osis: "2Sam", chapters: 24 }, VersificationBook { osis: "1Kgs", chapters: 22 },
    VersificationBook { osis: "2Kgs", chapters: 25 }, VersificationBook { osis: "Isa", chapters: 66 },
    VersificationBook { osis: "Jer", chapters: 52 }, VersificationBook { osis: "Ezek", chapters: 48 },
    VersificationBook { osis: "Hos", chapters: 14 }, VersificationBook { osis: "Joel", chapters: 4 },
    VersificationBook { osis: "Amos", chapters: 9 }, VersificationBook { osis: "Obad", chapters: 1 },
    VersificationBook { osis: "Jonah", chapters: 4 }, VersificationBook { osis: "Mic", chapters: 7 },
    VersificationBook { osis: "Nah", chapters: 3 }, VersificationBook { osis: "Hab", chapters: 3 },
    VersificationBook { osis: "Zeph", chapters: 3 }, VersificationBook { osis: "Hag", chapters: 2 },
    VersificationBook { osis: "Zech", chapters: 14 }, VersificationBook { osis: "Mal", chapters: 3 },
    VersificationBook { osis: "1Chr", chapters: 29 }, VersificationBook { osis: "2Chr", chapters: 36 },
    VersificationBook { osis: "Ps", chapters: 150 }, VersificationBook { osis: "Job", chapters: 42 },
    VersificationBook { osis: "Prov", chapters: 31 }, VersificationBook { osis: "Ruth", chapters: 4 },
    VersificationBook { osis: "Song", chapters: 8 }, VersificationBook { osis: "Eccl", chapters: 12 },
    VersificationBook { osis: "Lam", chapters: 5 }, VersificationBook { osis: "Esth", chapters: 10 },
    VersificationBook { osis: "Dan", chapters: 12 }, VersificationBook { osis: "Ezra", chapters: 10 },
    VersificationBook { osis: "Neh", chapters: 13 },
];

static OT_MT: &[VersificationBook] = &[
    VersificationBook { osis: "Gen", chapters: 50 }, VersificationBook { osis: "Exod", chapters: 40 },
    VersificationBook { osis: "Lev", chapters: 27 }, VersificationBook { osis: "Num", chapters: 36 },
    VersificationBook { osis: "Deut", chapters: 34 }, VersificationBook { osis: "Josh", chapters: 24 },
    VersificationBook { osis: "Judg", chapters: 21 }, VersificationBook { osis: "1Sam", chapters: 31 },
    VersificationBook { osis: "2Sam", chapters: 24 }, VersificationBook { osis: "1Kgs", chapters: 22 },
    VersificationBook { osis: "2Kgs", chapters: 25 }, VersificationBook { osis: "Isa", chapters: 66 },
    VersificationBook { osis: "Jer", chapters: 52 }, VersificationBook { osis: "Ezek", chapters: 48 },
    VersificationBook { osis: "Hos", chapters: 14 }, VersificationBook { osis: "Joel", chapters: 4 },
    VersificationBook { osis: "Amos", chapters: 9 }, VersificationBook { osis: "Obad", chapters: 1 },
    VersificationBook { osis: "Jonah", chapters: 4 }, VersificationBook { osis: "Mic", chapters: 7 },
    VersificationBook { osis: "Nah", chapters: 3 }, VersificationBook { osis: "Hab", chapters: 3 },
    VersificationBook { osis: "Zeph", chapters: 3 }, VersificationBook { osis: "Hag", chapters: 2 },
    VersificationBook { osis: "Zech", chapters: 14 }, VersificationBook { osis: "Mal", chapters: 3 },
    VersificationBook { osis: "Ps", chapters: 150 }, VersificationBook { osis: "Job", chapters: 42 },
    VersificationBook { osis: "Prov", chapters: 31 }, VersificationBook { osis: "Ruth", chapters: 4 },
    VersificationBook { osis: "Song", chapters: 8 }, VersificationBook { osis: "Eccl", chapters: 12 },
    VersificationBook { osis: "Lam", chapters: 5 }, VersificationBook { osis: "Esth", chapters: 10 },
    VersificationBook { osis: "Dan", chapters: 12 }, VersificationBook { osis: "Ezra", chapters: 10 },
    VersificationBook { osis: "Neh", chapters: 13 }, VersificationBook { osis: "1Chr", chapters: 29 },
    VersificationBook { osis: "2Chr", chapters: 36 },
];

static VM_KJV: &[u8] = &[
    31, 25, 24, 26, 32, 22, 24, 22, 29, 32, 32, 20, 18, 24, 21, 16, 27, 33, 38, 18, 34, 24, 20, 67,
    34, 35, 46, 22, 35, 43, 55, 32, 20, 31, 29, 43, 36, 30, 23, 23, 57, 38, 34, 34, 28, 34, 31, 22,
    33, 26, 22, 25, 22, 31, 23, 30, 25, 32, 35, 29, 10, 51, 22, 31, 27, 36, 16, 27, 25, 26, 36, 31,
    33, 18, 40, 37, 21, 43, 46, 38, 18, 35, 23, 35, 35, 38, 29, 31, 43, 38, 17, 16, 17, 35, 19, 30,
    38, 36, 24, 20, 47, 8, 59, 57, 33, 34, 16, 30, 37, 27, 24, 33, 44, 23, 55, 46, 34, 54, 34, 51,
    49, 31, 27, 89, 26, 23, 36, 35, 16, 33, 45, 41, 50, 13, 32, 22, 29, 35, 41, 30, 25, 18, 65, 23,
    31, 40, 16, 54, 42, 56, 29, 34, 13, 46, 37, 29, 49, 33, 25, 26, 20, 29, 22, 32, 32, 18, 29, 23,
    22, 20, 22, 21, 20, 23, 30, 25, 22, 19, 19, 26, 68, 29, 20, 30, 52, 29, 12, 18, 24, 17, 24, 15,
    27, 26, 35, 27, 43, 23, 24, 33, 15, 63, 10, 18, 28, 51, 9, 45, 34, 16, 33, 36, 23, 31, 24, 31,
    40, 25, 35, 57, 18, 40, 15, 25, 20, 20, 31, 13, 31, 30, 48, 25, 22, 23, 18, 22, 28, 36, 21, 22,
    12, 21, 17, 22, 27, 27, 15, 25, 23, 52, 35, 23, 58, 30, 24, 42, 15, 23, 29, 22, 44, 25, 12, 25,
    11, 31, 13, 27, 32, 39, 12, 25, 23, 29, 18, 13, 19, 27, 31, 39, 33, 37, 23, 29, 33, 43, 26, 22,
    51, 39, 25, 53, 46, 28, 34, 18, 38, 51, 66, 28, 29, 43, 33, 34, 31, 34, 34, 24, 46, 21, 43, 29,
    53, 18, 25, 27, 44, 27, 33, 20, 29, 37, 36, 21, 21, 25, 29, 38, 20, 41, 37, 37, 21, 26, 20, 37,
    20, 30, 54, 55, 24, 43, 26, 81, 40, 40, 44, 14, 47, 40, 14, 17, 29, 43, 27, 17, 19, 8, 30, 19,
    32, 31, 31, 32, 34, 21, 30, 17, 18, 17, 22, 14, 42, 22, 18, 31, 19, 23, 16, 22, 15, 19, 14, 19,
    34, 11, 37, 20, 12, 21, 27, 28, 23, 9, 27, 36, 27, 21, 33, 25, 33, 27, 23, 11, 70, 13, 24, 17,
    22, 28, 36, 15, 44, 11, 20, 32, 23, 19, 19, 73, 18, 38, 39, 36, 47, 31, 22, 23, 15, 17, 14, 14,
    10, 17, 32, 3, 22, 13, 26, 21, 27, 30, 21, 22, 35, 22, 20, 25, 28, 22, 35, 22, 16, 21, 29, 29,
    34, 30, 17, 25, 6, 14, 23, 28, 25, 31, 40, 22, 33, 37, 16, 33, 24, 41, 30, 24, 34, 17, 6, 12,
    8, 8, 12, 10, 17, 9, 20, 18, 7, 8, 6, 7, 5, 11, 15, 50, 14, 9, 13, 31, 6, 10, 22, 12,
    14, 9, 11, 12, 24, 11, 22, 22, 28, 12, 40, 22, 13, 17, 13, 11, 5, 26, 17, 11, 9, 14, 20, 23,
    19, 9, 6, 7, 23, 13, 11, 11, 17, 12, 8, 12, 11, 10, 13, 20, 7, 35, 36, 5, 24, 20, 28, 23,
    10, 12, 20, 72, 13, 19, 16, 8, 18, 12, 13, 17, 7, 18, 52, 17, 16, 15, 5, 23, 11, 13, 12, 9,
    9, 5, 8, 28, 22, 35, 45, 48, 43, 13, 31, 7, 10, 10, 9, 8, 18, 19, 2, 29, 176, 7, 8, 9,
    4, 8, 5, 6, 5, 6, 8, 8, 3, 18, 3, 3, 21, 26, 9, 8, 24, 13, 10, 7, 12, 15, 21, 10,
    20, 14, 9, 6, 33, 22, 35, 27, 23, 35, 27, 36, 18, 32, 31, 28, 25, 35, 33, 33, 28, 24, 29, 30,
    31, 29, 35, 34, 28, 28, 27, 28, 27, 33, 31, 18, 26, 22, 16, 20, 12, 29, 17, 18, 20, 10, 14, 17,
    17, 11, 16, 16, 13, 13, 14, 31, 22, 26, 6, 30, 13, 25, 22, 21, 34, 16, 6, 22, 32, 9, 14, 14,
    7, 25, 6, 17, 25, 18, 23, 12, 21, 13, 29, 24, 33, 9, 20, 24, 17, 10, 22, 38, 22, 8, 31, 29,
    25, 28, 28, 25, 13, 15, 22, 26, 11, 23, 15, 12, 17, 13, 12, 21, 14, 21, 22, 11, 12, 19, 12, 25,
    24, 19, 37, 25, 31, 31, 30, 34, 22, 26, 25, 23, 17, 27, 22, 21, 21, 27, 23, 15, 18, 14, 30, 40,
    10, 38, 24, 22, 17, 32, 24, 40, 44, 26, 22, 19, 32, 21, 28, 18, 16, 18, 22, 13, 30, 5, 28, 7,
    47, 39, 46, 64, 34, 22, 22, 66, 22, 22, 28, 10, 27, 17, 17, 14, 27, 18, 11, 22, 25, 28, 23, 23,
    8, 63, 24, 32, 14, 49, 32, 31, 49, 27, 17, 21, 36, 26, 21, 26, 18, 32, 33, 31, 15, 38, 28, 23,
    29, 49, 26, 20, 27, 31, 25, 24, 23, 35, 21, 49, 30, 37, 31, 28, 28, 27, 27, 21, 45, 13, 11, 23,
    5, 19, 15, 11, 16, 14, 17, 15, 12, 14, 16, 9, 20, 32, 21, 15, 16, 15, 13, 27, 14, 17, 14, 15,
    21, 17, 10, 10, 11, 16, 13, 12, 13, 15, 16, 20, 15, 13, 19, 17, 20, 19, 18, 15, 20, 15, 23, 21,
    13, 10, 14, 11, 15, 14, 23, 17, 12, 17, 14, 9, 21, 14, 17, 18, 6, 25, 23, 17, 25, 48, 34, 29,
    34, 38, 42, 30, 50, 58, 36, 39, 28, 27, 35, 30, 34, 46, 46, 39, 51, 46, 75, 66, 20, 45, 28, 35,
    41, 43, 56, 37, 38, 50, 52, 33, 44, 37, 72, 47, 20, 80, 52, 38, 44, 39, 49, 50, 56, 62, 42, 54,
    59, 35, 35, 32, 31, 37, 43, 48, 47, 38, 71, 56, 53, 51, 25, 36, 54, 47, 71, 53, 59, 41, 42, 57,
    50, 38, 31, 27, 33, 26, 40, 42, 31, 25, 26, 47, 26, 37, 42, 15, 60, 40, 43, 48, 30, 25, 52, 28,
    41, 40, 34, 28, 41, 38, 40, 30, 35, 27, 27, 32, 44, 31, 32, 29, 31, 25, 21, 23, 25, 39, 33, 21,
    36, 21, 14, 23, 33, 27, 31, 16, 23, 21, 13, 20, 40, 13, 27, 33, 34, 31, 13, 40, 58, 24, 24, 17,
    18, 18, 21, 18, 16, 24, 15, 18, 33, 21, 14, 24, 21, 29, 31, 26, 18, 23, 22, 21, 32, 33, 24, 30,
    30, 21, 23, 29, 23, 25, 18, 10, 20, 13, 18, 28, 12, 17, 18, 20, 15, 16, 16, 25, 21, 18, 26, 17,
    22, 16, 15, 15, 25, 14, 18, 19, 16, 14, 20, 28, 13, 28, 39, 40, 29, 25, 27, 26, 18, 17, 20, 25,
    25, 22, 19, 14, 21, 22, 18, 10, 29, 24, 21, 21, 13, 14, 25, 20, 29, 22, 11, 14, 17, 17, 13, 21,
    11, 19, 17, 18, 20, 8, 21, 18, 24, 21, 15, 27, 21,
];

static VM_KJVA: &[u8] = &[
    31, 25, 24, 26, 32, 22, 24, 22, 29, 32, 32, 20, 18, 24, 21, 16, 27, 33, 38, 18, 34, 24, 20, 67,
    34, 35, 46, 22, 35, 43, 55, 32, 20, 31, 29, 43, 36, 30, 23, 23, 57, 38, 34, 34, 28, 34, 31, 22,
    33, 26, 22, 25, 22, 31, 23, 30, 25, 32, 35, 29, 10, 51, 22, 31, 27, 36, 16, 27, 25, 26, 36, 31,
    33, 18, 40, 37, 21, 43, 46, 38, 18, 35, 23, 35, 35, 38, 29, 31, 43, 38, 17, 16, 17, 35, 19, 30,
    38, 36, 24, 20, 47, 8, 59, 57, 33, 34, 16, 30, 37, 27, 24, 33, 44, 23, 55, 46, 34, 54, 34, 51,
    49, 31, 27, 89, 26, 23, 36, 35, 16, 33, 45, 41, 50, 13, 32, 22, 29, 35, 41, 30, 25, 18, 65, 23,
    31, 40, 16, 54, 42, 56, 29, 34, 13, 46, 37, 29, 49, 33, 25, 26, 20, 29, 22, 32, 32, 18, 29, 23,
    22, 20, 22, 21, 20, 23, 30, 25, 22, 19, 19, 26, 68, 29, 20, 30, 52, 29, 12, 18, 24, 17, 24, 15,
    27, 26, 35, 27, 43, 23, 24, 33, 15, 63, 10, 18, 28, 51, 9, 45, 34, 16, 33, 36, 23, 31, 24, 31,
    40, 25, 35, 57, 18, 40, 15, 25, 20, 20, 31, 13, 31, 30, 48, 25, 22, 23, 18, 22, 28, 36, 21, 22,
    12, 21, 17, 22, 27, 27, 15, 25, 23, 52, 35, 23, 58, 30, 24, 42, 15, 23, 29, 22, 44, 25, 12, 25,
    11, 31, 13, 27, 32, 39, 12, 25, 23, 29, 18, 13, 19, 27, 31, 39, 33, 37, 23, 29, 33, 43, 26, 22,
    51, 39, 25, 53, 46, 28, 34, 18, 38, 51, 66, 28, 29, 43, 33, 34, 31, 34, 34, 24, 46, 21, 43, 29,
    53, 18, 25, 27, 44, 27, 33, 20, 29, 37, 36, 21, 21, 25, 29, 38, 20, 41, 37, 37, 21, 26, 20, 37,
    20, 30, 54, 55, 24, 43, 26, 81, 40, 40, 44, 14, 47, 40, 14, 17, 29, 43, 27, 17, 19, 8, 30, 19,
    32, 31, 31, 32, 34, 21, 30, 17, 18, 17, 22, 14, 42, 22, 18, 31, 19, 23, 16, 22, 15, 19, 14, 19,
    34, 11, 37, 20, 12, 21, 27, 28, 23, 9, 27, 36, 27, 21, 33, 25, 33, 27, 23, 11, 70, 13, 24, 17,
    22, 28, 36, 15, 44, 11, 20, 32, 23, 19, 19, 73, 18, 38, 39, 36, 47, 31, 22, 23, 15, 17, 14, 14,
    10, 17, 32, 3, 22, 13, 26, 21, 27, 30, 21, 22, 35, 22, 20, 25, 28, 22, 35, 22, 16, 21, 29, 29,
    34, 30, 17, 25, 6, 14, 23, 28, 25, 31, 40, 22, 33, 37, 16, 33, 24, 41, 30, 24, 34, 17, 6, 12,
    8, 8, 12, 10, 17, 9, 20, 18, 7, 8, 6, 7, 5, 11, 15, 50, 14, 9, 13, 31, 6, 10, 22, 12,
    14, 9, 11, 12, 24, 11, 22, 22, 28, 12, 40, 22, 13, 17, 13, 11, 5, 26, 17, 11, 9, 14, 20, 23,
    19, 9, 6, 7, 23, 13, 11, 11, 17, 12, 8, 12, 11, 10, 13, 20, 7, 35, 36, 5, 24, 20, 28, 23,
    10, 12, 20, 72, 13, 19, 16, 8, 18, 12, 13, 17, 7, 18, 52, 17, 16, 15, 5, 23, 11, 13, 12, 9,
    9, 5, 8, 28, 22, 35, 45, 48, 43, 13, 31, 7, 10, 10, 9, 8, 18, 19, 2, 29, 176, 7, 8, 9,
    4, 8, 5, 6, 5, 6, 8, 8, 3, 18, 3, 3, 21, 26, 9, 8, 24, 13, 10, 7, 12, 15, 21, 10,
    20, 14, 9, 6, 33, 22, 35, 27, 23, 35, 27, 36, 18, 32, 31, 28, 25, 35, 33, 33, 28, 24, 29, 30,
    31, 29, 35, 34, 28, 28, 27, 28, 27, 33, 31, 18, 26, 22, 16, 20, 12, 29, 17, 18, 20, 10, 14, 17,
    17, 11, 16, 16, 13, 13, 14, 31, 22, 26, 6, 30, 13, 25, 22, 21, 34, 16, 6, 22, 32, 9, 14, 14,
    7, 25, 6, 17, 25, 18, 23, 12, 21, 13, 29, 24, 33, 9, 20, 24, 17, 10, 22, 38, 22, 8, 31, 29,
    25, 28, 28, 25, 13, 15, 22, 26, 11, 23, 15, 12, 17, 13, 12, 21, 14, 21, 22, 11, 12, 19, 12, 25,
    24, 19, 37, 25, 31, 31, 30, 34, 22, 26, 25, 23, 17, 27, 22, 21, 21, 27, 23, 15, 18, 14, 30, 40,
    10, 38, 24, 22, 17, 32, 24, 40, 44, 26, 22, 19, 32, 21, 28, 18, 16, 18, 22, 13, 30, 5, 28, 7,
    47, 39, 46, 64, 34, 22, 22, 66, 22, 22, 28, 10, 27, 17, 17, 14, 27, 18, 11, 22, 25, 28, 23, 23,
    8, 63, 24, 32, 14, 49, 32, 31, 49, 27, 17, 21, 36, 26, 21, 26, 18, 32, 33, 31, 15, 38, 28, 23,
    29, 49, 26, 20, 27, 31, 25, 24, 23, 35, 21, 49, 30, 37, 31, 28, 28, 27, 27, 21, 45, 13, 11, 23,
    5, 19, 15, 11, 16, 14, 17, 15, 12, 14, 16, 9, 20, 32, 21, 15, 16, 15, 13, 27, 14, 17, 14, 15,
    21, 17, 10, 10, 11, 16, 13, 12, 13, 15, 16, 20, 15, 13, 19, 17, 20, 19, 18, 15, 20, 15, 23, 21,
    13, 10, 14, 11, 15, 14, 23, 17, 12, 17, 14, 9, 21, 14, 17, 18, 6, 58, 30, 24, 63, 73, 34, 15,
    96, 55, 40, 48, 36, 52, 56, 59, 70, 63, 47, 59, 46, 51, 58, 48, 63, 78, 22, 14, 17, 21, 22, 17,
    18, 21, 6, 12, 19, 22, 18, 15, 16, 28, 10, 15, 24, 21, 32, 36, 14, 23, 23, 20, 20, 19, 13, 25,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 13, 12, 6, 18, 19, 16, 24, 16, 24, 19, 20, 23, 25, 30, 21,
    18, 21, 26, 27, 19, 31, 19, 29, 21, 25, 22, 30, 18, 31, 31, 15, 37, 36, 19, 18, 31, 34, 18, 26,
    27, 20, 30, 32, 33, 30, 32, 28, 27, 28, 34, 26, 29, 30, 26, 28, 25, 31, 24, 31, 26, 20, 26, 31,
    34, 35, 30, 24, 25, 33, 22, 26, 20, 25, 25, 16, 29, 30, 22, 35, 37, 37, 9, 73, 68, 64, 42, 1,
    64, 70, 60, 61, 68, 63, 50, 32, 73, 89, 74, 53, 53, 49, 41, 24, 36, 32, 40, 50, 27, 31, 42, 36,
    29, 38, 38, 45, 26, 46, 39, 25, 23, 17, 25, 48, 34, 29, 34, 38, 42, 30, 50, 58, 36, 39, 28, 27,
    35, 30, 34, 46, 46, 39, 51, 46, 75, 66, 20, 45, 28, 35, 41, 43, 56, 37, 38, 50, 52, 33, 44, 37,
    72, 47, 20, 80, 52, 38, 44, 39, 49, 50, 56, 62, 42, 54, 59, 35, 35, 32, 31, 37, 43, 48, 47, 38,
    71, 56, 53, 51, 25, 36, 54, 47, 71, 53, 59, 41, 42, 57, 50, 38, 31, 27, 33, 26, 40, 42, 31, 25,
    26, 47, 26, 37, 42, 15, 60, 40, 43, 48, 30, 25, 52, 28, 41, 40, 34, 28, 41, 38, 40, 30, 35, 27,
    27, 32, 44, 31, 32, 29, 31, 25, 21, 23, 25, 39, 33, 21, 36, 21, 14, 23, 33, 27, 31, 16, 23, 21,
    13, 20, 40, 13, 27, 33, 34, 31, 13, 40, 58, 24, 24, 17, 18, 18, 21, 18, 16, 24, 15, 18, 33, 21,
    14, 24, 21, 29, 31, 26, 18, 23, 22, 21, 32, 33, 24, 30, 30, 21, 23, 29, 23, 25, 18, 10, 20, 13,
    18, 28, 12, 17, 18, 20, 15, 16, 16, 25, 21, 18, 26, 17, 22, 16, 15, 15, 25, 14, 18, 19, 16, 14,
    20, 28, 13, 28, 39, 40, 29, 25, 27, 26, 18, 17, 20, 25, 25, 22, 19, 14, 21, 22, 18, 10, 29, 24,
    21, 21, 13, 14, 25, 20, 29, 22, 11, 14, 17, 17, 13, 21, 11, 19, 17, 18, 20, 8, 21, 18, 24, 21,
    15, 27, 21,
];

static VM_NRSV: &[u8] = &[
    31, 25, 24, 26, 32, 22, 24, 22, 29, 32, 32, 20, 18, 24, 21, 16, 27, 33, 38, 18, 34, 24, 20, 67,
    34, 35, 46, 22, 35, 43, 55, 32, 20, 31, 29, 43, 36, 30, 23, 23, 57, 38, 34, 34, 28, 34, 31, 22,
    33, 26, 22, 25, 22, 31, 23, 30, 25, 32, 35, 29, 10, 51, 22, 31, 27, 36, 16, 27, 25, 26, 36, 31,
    33, 18, 40, 37, 21, 43, 46, 38, 18, 35, 23, 35, 35, 38, 29, 31, 43, 38, 17, 16, 17, 35, 19, 30,
    38, 36, 24, 20, 47, 8, 59, 57, 33, 34, 16, 30, 37, 27, 24, 33, 44, 23, 55, 46, 34, 54, 34, 51,
    49, 31, 27, 89, 26, 23, 36, 35, 16, 33, 45, 41, 50, 13, 32, 22, 29, 35, 41, 30, 25, 18, 65, 23,
    31, 40, 16, 54, 42, 56, 29, 34, 13, 46, 37, 29, 49, 33, 25, 26, 20, 29, 22, 32, 32, 18, 29, 23,
    22, 20, 22, 21, 20, 23, 30, 25, 22, 19, 19, 26, 68, 29, 20, 30, 52, 29, 12, 18, 24, 17, 24, 15,
    27, 26, 35, 27, 43, 23, 24, 33, 15, 63, 10, 18, 28, 51, 9, 45, 34, 16, 33, 36, 23, 31, 24, 31,
    40, 25, 35, 57, 18, 40, 15, 25, 20, 20, 31, 13, 31, 30, 48, 25, 22, 23, 18, 22, 28, 36, 21, 22,
    12, 21, 17, 22, 27, 27, 15, 25, 23, 52, 35, 23, 58, 30, 24, 42, 15, 23, 29, 22, 44, 25, 12, 25,
    11, 31, 13, 27, 32, 39, 12, 25, 23, 29, 18, 13, 19, 27, 31, 39, 33, 37, 23, 29, 33, 43, 26, 22,
    51, 39, 25, 53, 46, 28, 34, 18, 38, 51, 66, 28, 29, 43, 33, 34, 31, 34, 34, 24, 46, 21, 43, 29,
    53, 18, 25, 27, 44, 27, 33, 20, 29, 37, 36, 21, 21, 25, 29, 38, 20, 41, 37, 37, 21, 26, 20, 37,
    20, 30, 54, 55, 24, 43, 26, 81, 40, 40, 44, 14, 47, 40, 14, 17, 29, 43, 27, 17, 19, 8, 30, 19,
    32, 31, 31, 32, 34, 21, 30, 17, 18, 17, 22, 14, 42, 22, 18, 31, 19, 23, 16, 22, 15, 19, 14, 19,
    34, 11, 37, 20, 12, 21, 27, 28, 23, 9, 27, 36, 27, 21, 33, 25, 33, 27, 23, 11, 70, 13, 24, 17,
    22, 28, 36, 15, 44, 11, 20, 32, 23, 19, 19, 73, 18, 38, 39, 36, 47, 31, 22, 23, 15, 17, 14, 14,
    10, 17, 32, 3, 22, 13, 26, 21, 27, 30, 21, 22, 35, 22, 20, 25, 28, 22, 35, 22, 16, 21, 29, 29,
    34, 30, 17, 25, 6, 14, 23, 28, 25, 31, 40, 22, 33, 37, 16, 33, 24, 41, 30, 24, 34, 17, 6, 12,
    8, 8, 12, 10, 17, 9, 20, 18, 7, 8, 6, 7, 5, 11, 15, 50, 14, 9, 13, 31, 6, 10, 22, 12,
    14, 9, 11, 12, 24, 11, 22, 22, 28, 12, 40, 22, 13, 17, 13, 11, 5, 26, 17, 11, 9, 14, 20, 23,
    19, 9, 6, 7, 23, 13, 11, 11, 17, 12, 8, 12, 11, 10, 13, 20, 7, 35, 36, 5, 24, 20, 28, 23,
    10, 12, 20, 72, 13, 19, 16, 8, 18, 12, 13, 17, 7, 18, 52, 17, 16, 15, 5, 23, 11, 13, 12, 9,
    9, 5, 8, 28, 22, 35, 45, 48, 43, 13, 31, 7, 10, 10, 9, 8, 18, 19, 2, 29, 176, 7, 8, 9,
    4, 8, 5, 6, 5, 6, 8, 8, 3, 18, 3, 3, 21, 26, 9, 8, 24, 13, 10, 7, 12, 15, 21, 10,
    20, 14, 9, 6, 33, 22, 35, 27, 23, 35, 27, 36, 18, 32, 31, 28, 25, 35, 33, 33, 28, 24, 29, 30,
    31, 29, 35, 34, 28, 28, 27, 28, 27, 33, 31, 18, 26, 22, 16, 20, 12, 29, 17, 18, 20, 10, 14, 17,
    17, 11, 16, 16, 13, 13, 14, 31, 22, 26, 6, 30, 13, 25, 22, 21, 34, 16, 6, 22, 32, 9, 14, 14,
    7, 25, 6, 17, 25, 18, 23, 12, 21, 13, 29, 24, 33, 9, 20, 24, 17, 10, 22, 38, 22, 8, 31, 29,
    25, 28, 28, 25, 13, 15, 22, 26, 11, 23, 15, 12, 17, 13, 12, 21, 14, 21, 22, 11, 12, 19, 12, 25,
    24, 19, 37, 25, 31, 31, 30, 34, 22, 26, 25, 23, 17, 27, 22, 21, 21, 27, 23, 15, 18, 14, 30, 40,
    10, 38, 24, 22, 17, 32, 24, 40, 44, 26, 22, 19, 32, 21, 28, 18, 16, 18, 22, 13, 30, 5, 28, 7,
    47, 39, 46, 64, 34, 22, 22, 66, 22, 22, 28, 10, 27, 17, 17, 14, 27, 18, 11, 22, 25, 28, 23, 23,
    8, 63, 24, 32, 14, 49, 32, 31, 49, 27, 17, 21, 36, 26, 21, 26, 18, 32, 33, 31, 15, 38, 28, 23,
    29, 49, 26, 20, 27, 31, 25, 24, 23, 35, 21, 49, 30, 37, 31, 28, 28, 27, 27, 21, 45, 13, 11, 23,
    5, 19, 15, 11, 16, 14, 17, 15, 12, 14, 16, 9, 20, 32, 21, 15, 16, 15, 13, 27, 14, 17, 14, 15,
    21, 17, 10, 10, 11, 16, 13, 12, 13, 15, 16, 20, 15, 13, 19, 17, 20, 19, 18, 15, 20, 15, 23, 21,
    13, 10, 14, 11, 15, 14, 23, 17, 12, 17, 14, 9, 21, 14, 17, 18, 6, 25, 23, 17, 25, 48, 34, 29,
    34, 38, 42, 30, 50, 58, 36, 39, 28, 27, 35, 30, 34, 46, 46, 39, 51, 46, 75, 66, 20, 45, 28, 35,
    41, 43, 56, 37, 38, 50, 52, 33, 44, 37, 72, 47, 20, 80, 52, 38, 44, 39, 49, 50, 56, 62, 42, 54,
    59, 35, 35, 32, 31, 37, 43, 48, 47, 38, 71, 56, 53, 51, 25, 36, 54, 47, 71, 53, 59, 41, 42, 57,
    50, 38, 31, 27, 33, 26, 40, 42, 31, 25, 26, 47, 26, 37, 42, 15, 60, 40, 43, 48, 30, 25, 52, 28,
    41, 40, 34, 28, 41, 38, 40, 30, 35, 27, 27, 32, 44, 31, 32, 29, 31, 25, 21, 23, 25, 39, 33, 21,
    36, 21, 14, 23, 33, 27, 31, 16, 23, 21, 13, 20, 40, 13, 27, 33, 34, 31, 13, 40, 58, 24, 24, 17,
    18, 18, 21, 18, 16, 24, 15, 18, 33, 21, 14, 24, 21, 29, 31, 26, 18, 23, 22, 21, 32, 33, 24, 30,
    30, 21, 23, 29, 23, 25, 18, 10, 20, 13, 18, 28, 12, 17, 18, 20, 15, 16, 16, 25, 21, 18, 26, 17,
    22, 16, 15, 15, 25, 14, 18, 19, 16, 14, 20, 28, 13, 28, 39, 40, 29, 25, 27, 26, 18, 17, 20, 25,
    25, 22, 19, 14, 21, 22, 18, 10, 29, 24, 21, 21, 13, 15, 25, 20, 29, 22, 11, 14, 17, 17, 13, 21,
    11, 19, 18, 18, 20, 8, 21, 18, 24, 21, 15, 27, 21,
];

static VM_NRSVA: &[u8] = &[
    31, 25, 24, 26, 32, 22, 24, 22, 29, 32, 32, 20, 18, 24, 21, 16, 27, 33, 38, 18, 34, 24, 20, 67,
    34, 35, 46, 22, 35, 43, 55, 32, 20, 31, 29, 43, 36, 30, 23, 23, 57, 38, 34, 34, 28, 34, 31, 22,
    33, 26, 22, 25, 22, 31, 23, 30, 25, 32, 35, 29, 10, 51, 22, 31, 27, 36, 16, 27, 25, 26, 36, 31,
    33, 18, 40, 37, 21, 43, 46, 38, 18, 35, 23, 35, 35, 38, 29, 31, 43, 38, 17, 16, 17, 35, 19, 30,
    38, 36, 24, 20, 47, 8, 59, 57, 33, 34, 16, 30, 37, 27, 24, 33, 44, 23, 55, 46, 34, 54, 34, 51,
    49, 31, 27, 89, 26, 23, 36, 35, 16, 33, 45, 41, 50, 13, 32, 22, 29, 35, 41, 30, 25, 18, 65, 23,
    31, 40, 16, 54, 42, 56, 29, 34, 13, 46, 37, 29, 49, 33, 25, 26, 20, 29, 22, 32, 32, 18, 29, 23,
    22, 20, 22, 21, 20, 23, 30, 25, 22, 19, 19, 26, 68, 29, 20, 30, 52, 29, 12, 18, 24, 17, 24, 15,
    27, 26, 35, 27, 43, 23, 24, 33, 15, 63, 10, 18, 28, 51, 9, 45, 34, 16, 33, 36, 23, 31, 24, 31,
    40, 25, 35, 57, 18, 40, 15, 25, 20, 20, 31, 13, 31, 30, 48, 25, 22, 23, 18, 22, 28, 36, 21, 22,
    12, 21, 17, 22, 27, 27, 15, 25, 23, 52, 35, 23, 58, 30, 24, 42, 15, 23, 29, 22, 44, 25, 12, 25,
    11, 31, 13, 27, 32, 39, 12, 25, 23, 29, 18, 13, 19, 27, 31, 39, 33, 37, 23, 29, 33, 43, 26, 22,
    51, 39, 25, 53, 46, 28, 34, 18, 38, 51, 66, 28, 29, 43, 33, 34, 31, 34, 34, 24, 46, 21, 43, 29,
    53, 18, 25, 27, 44, 27, 33, 20, 29, 37, 36, 21, 21, 25, 29, 38, 20, 41, 37, 37, 21, 26, 20, 37,
    20, 30, 54, 55, 24, 43, 26, 81, 40, 40, 44, 14, 47, 40, 14, 17, 29, 43, 27, 17, 19, 8, 30, 19,
    32, 31, 31, 32, 34, 21, 30, 17, 18, 17, 22, 14, 42, 22, 18, 31, 19, 23, 16, 22, 15, 19, 14, 19,
    34, 11, 37, 20, 12, 21, 27, 28, 23, 9, 27, 36, 27, 21, 33, 25, 33, 27, 23, 11, 70, 13, 24, 17,
    22, 28, 36, 15, 44, 11, 20, 32, 23, 19, 19, 73, 18, 38, 39, 36, 47, 31, 22, 23, 15, 17, 14, 14,
    10, 17, 32, 3, 22, 13, 26, 21, 27, 30, 21, 22, 35, 22, 20, 25, 28, 22, 35, 22, 16, 21, 29, 29,
    34, 30, 17, 25, 6, 14, 23, 28, 25, 31, 40, 22, 33, 37, 16, 33, 24, 41, 30, 24, 34, 17, 6, 12,
    8, 8, 12, 10, 17, 9, 20, 18, 7, 8, 6, 7, 5, 11, 15, 50, 14, 9, 13, 31, 6, 10, 22, 12,
    14, 9, 11, 12, 24, 11, 22, 22, 28, 12, 40, 22, 13, 17, 13, 11, 5, 26, 17, 11, 9, 14, 20, 23,
    19, 9, 6, 7, 23, 13, 11, 11, 17, 12, 8, 12, 11, 10, 13, 20, 7, 35, 36, 5, 24, 20, 28, 23,
    10, 12, 20, 72, 13, 19, 16, 8, 18, 12, 13, 17, 7, 18, 52, 17, 16, 15, 5, 23, 11, 13, 12, 9,
    9, 5, 8, 28, 22, 35, 45, 48, 43, 13, 31, 7, 10, 10, 9, 8, 18, 19, 2, 29, 176, 7, 8, 9,
    4, 8, 5, 6, 5, 6, 8, 8, 3, 18, 3, 3, 21, 26, 9, 8, 24, 13, 10, 7, 12, 15, 21, 10,
    20, 14, 9, 6, 33, 22, 35, 27, 23, 35, 27, 36, 18, 32, 31, 28, 25, 35, 33, 33, 28, 24, 29, 30,
    31, 29, 35, 34, 28, 28, 27, 28, 27, 33, 31, 18, 26, 22, 16, 20, 12, 29, 17, 18, 20, 10, 14, 17,
    17, 11, 16, 16, 13, 13, 14, 31, 22, 26, 6, 30, 13, 25, 22, 21, 34, 16, 6, 22, 32, 9, 14, 14,
    7, 25, 6, 17, 25, 18, 23, 12, 21, 13, 29, 24, 33, 9, 20, 24, 17, 10, 22, 38, 22, 8, 31, 29,
    25, 28, 28, 25, 13, 15, 22, 26, 11, 23, 15, 12, 17, 13, 12, 21, 14, 21, 22, 11, 12, 19, 12, 25,
    24, 19, 37, 25, 31, 31, 30, 34, 22, 26, 25, 23, 17, 27, 22, 21, 21, 27, 23, 15, 18, 14, 30, 40,
    10, 38, 24, 22, 17, 32, 24, 40, 44, 26, 22, 19, 32, 21, 28, 18, 16, 18, 22, 13, 30, 5, 28, 7,
    47, 39, 46, 64, 34, 22, 22, 66, 22, 22, 28, 10, 27, 17, 17, 14, 27, 18, 11, 22, 25, 28, 23, 23,
    8, 63, 24, 32, 14, 49, 32, 31, 49, 27, 17, 21, 36, 26, 21, 26, 18, 32, 33, 31, 15, 38, 28, 23,
    29, 49, 26, 20, 27, 31, 25, 24, 23, 35, 21, 49, 30, 37, 31, 28, 28, 27, 27, 21, 45, 13, 11, 23,
    5, 19, 15, 11, 16, 14, 17, 15, 12, 14, 16, 9, 20, 32, 21, 15, 16, 15, 13, 27, 14, 17, 14, 15,
    21, 17, 10, 10, 11, 16, 13, 12, 13, 15, 16, 20, 15, 13, 19, 17, 20, 19, 18, 15, 20, 15, 23, 21,
    13, 10, 14, 11, 15, 14, 23, 17, 12, 17, 14, 9, 21, 14, 17, 18, 6, 22, 14, 17, 21, 22, 18, 16,
    21, 6, 13, 18, 22, 17, 15, 16, 28, 10, 15, 24, 21, 32, 36, 14, 23, 23, 20, 20, 19, 14, 25, 22,
    23, 15, 17, 14, 14, 10, 17, 32, 13, 12, 6, 18, 19, 16, 24, 16, 24, 19, 20, 23, 25, 30, 21, 18,
    21, 26, 27, 19, 31, 19, 29, 21, 25, 22, 30, 18, 31, 31, 15, 37, 36, 19, 18, 31, 34, 18, 26, 27,
    20, 30, 32, 33, 30, 31, 28, 27, 27, 34, 26, 29, 30, 26, 28, 25, 31, 24, 33, 31, 26, 31, 31, 34,
    35, 30, 22, 25, 33, 23, 26, 20, 25, 25, 16, 29, 30, 22, 35, 37, 37, 9, 73, 68, 64, 42, 64, 70,
    60, 61, 68, 63, 50, 32, 73, 89, 74, 53, 53, 49, 41, 24, 36, 32, 40, 50, 27, 31, 42, 36, 29, 38,
    38, 45, 26, 46, 39, 58, 30, 24, 63, 73, 34, 15, 96, 55, 15, 7, 29, 33, 30, 21, 51, 41, 23, 40,
    48, 36, 52, 56, 59, 140, 63, 47, 59, 46, 51, 58, 48, 63, 78, 35, 24, 21, 26, 38, 35, 23, 29, 32,
    21, 27, 19, 27, 20, 32, 25, 24, 24, 25, 23, 17, 25, 48, 34, 29, 34, 38, 42, 30, 50, 58, 36, 39,
    28, 27, 35, 30, 34, 46, 46, 39, 51, 46, 75, 66, 20, 45, 28, 35, 41, 43, 56, 37, 38, 50, 52, 33,
    44, 37, 72, 47, 20, 80, 52, 38, 44, 39, 49, 50, 56, 62, 42, 54, 59, 35, 35, 32, 31, 37, 43, 48,
    47, 38, 71, 56, 53, 51, 25, 36, 54, 47, 71, 53, 59, 41, 42, 57, 50, 38, 31, 27, 33, 26, 40, 42,
    31, 25, 26, 47, 26, 37, 42, 15, 60, 40, 43, 48, 30, 25, 52, 28, 41, 40, 34, 28, 41, 38, 40, 30,
    35, 27, 27, 32, 44, 31, 32, 29, 31, 25, 21, 23, 25, 39, 33, 21, 36, 21, 14, 23, 33, 27, 31, 16,
    23, 21, 13, 20, 40, 13, 27, 33, 34, 31, 13, 40, 58, 24, 24, 17, 18, 18, 21, 18, 16, 24, 15, 18,
    33, 21, 14, 24, 21, 29, 31, 26, 18, 23, 22, 21, 32, 33, 24, 30, 30, 21, 23, 29, 23, 25, 18, 10,
    20, 13, 18, 28, 12, 17, 18, 20, 15, 16, 16, 25, 21, 18, 26, 17, 22, 16, 15, 15, 25, 14, 18, 19,
    16, 14, 20, 28, 13, 28, 39, 40, 29, 25, 27, 26, 18, 17, 20, 25, 25, 22, 19, 14, 21, 22, 18, 10,
    29, 24, 21, 21, 13, 15, 25, 20, 29, 22, 11, 14, 17, 17, 13, 21, 11, 19, 18, 18, 20, 8, 21, 18,
    24, 21, 15, 27, 21,
];

static VM_CATHOLIC: &[u8] = &[
    31, 25, 24, 26, 32, 22, 24, 22, 29, 32, 32, 20, 18, 24, 21, 16, 27, 33, 38, 18, 34, 24, 20, 67,
    34, 35, 46, 22, 35, 43, 54, 33, 20, 31, 29, 43, 36, 30, 23, 23, 57, 38, 34, 34, 28, 34, 31, 22,
    33, 26, 22, 25, 22, 31, 23, 30, 29, 28, 35, 29, 10, 51, 22, 31, 27, 36, 16, 27, 25, 26, 37, 30,
    33, 18, 40, 37, 21, 43, 46, 38, 18, 35, 23, 35, 35, 38, 29, 31, 43, 38, 17, 16, 17, 35, 26, 23,
    38, 36, 24, 20, 47, 8, 59, 57, 33, 34, 16, 30, 37, 27, 24, 33, 44, 23, 55, 46, 34, 54, 34, 51,
    49, 31, 27, 89, 26, 23, 36, 35, 16, 33, 45, 41, 35, 28, 32, 22, 29, 35, 41, 30, 25, 19, 66, 23,
    31, 39, 17, 54, 42, 56, 29, 34, 13, 46, 37, 29, 49, 33, 25, 26, 20, 29, 22, 32, 31, 19, 29, 23,
    22, 20, 22, 21, 20, 23, 29, 26, 22, 19, 19, 26, 69, 28, 20, 30, 52, 29, 12, 18, 24, 17, 24, 15,
    27, 26, 35, 27, 43, 23, 24, 33, 15, 63, 10, 18, 28, 51, 9, 45, 34, 16, 33, 36, 23, 31, 24, 32,
    40, 25, 35, 57, 18, 40, 15, 25, 20, 20, 31, 13, 31, 30, 48, 25, 22, 23, 18, 22, 28, 36, 21, 22,
    12, 21, 17, 22, 27, 27, 15, 25, 23, 52, 35, 23, 58, 30, 24, 42, 16, 23, 28, 23, 44, 25, 12, 25,
    11, 31, 13, 27, 32, 39, 12, 25, 23, 29, 18, 13, 19, 27, 31, 39, 33, 37, 23, 29, 32, 44, 26, 22,
    51, 39, 25, 53, 46, 28, 20, 32, 38, 51, 66, 28, 29, 43, 33, 34, 31, 34, 34, 24, 46, 21, 43, 29,
    54, 18, 25, 27, 44, 27, 33, 20, 29, 37, 36, 20, 22, 25, 29, 38, 20, 41, 37, 37, 21, 26, 20, 37,
    20, 30, 54, 55, 24, 43, 41, 66, 40, 40, 44, 14, 47, 41, 14, 17, 29, 43, 27, 17, 19, 8, 30, 19,
    32, 31, 31, 32, 34, 21, 30, 18, 17, 17, 22, 14, 42, 22, 18, 31, 19, 23, 16, 23, 14, 19, 14, 19,
    34, 11, 37, 20, 12, 21, 27, 28, 23, 9, 27, 36, 27, 21, 33, 25, 33, 27, 23, 11, 70, 13, 24, 17,
    22, 28, 36, 15, 44, 11, 20, 38, 17, 19, 19, 73, 18, 37, 40, 36, 47, 31, 22, 14, 17, 21, 23, 19,
    17, 21, 6, 14, 19, 22, 18, 15, 16, 28, 10, 15, 24, 21, 32, 36, 14, 23, 23, 20, 20, 19, 14, 25,
    22, 23, 15, 17, 14, 14, 10, 17, 32, 3, 64, 70, 60, 61, 68, 63, 50, 32, 73, 89, 74, 54, 53, 49,
    41, 24, 36, 32, 40, 50, 27, 31, 42, 36, 29, 38, 38, 46, 26, 46, 39, 22, 13, 26, 21, 27, 30, 21,
    22, 35, 22, 20, 25, 28, 22, 35, 22, 16, 21, 29, 29, 34, 30, 17, 25, 14, 14, 24, 28, 25, 31, 40,
    22, 33, 37, 16, 33, 24, 41, 30, 32, 26, 17, 6, 12, 9, 9, 13, 11, 18, 10, 21, 18, 7, 9, 6,
    7, 5, 11, 15, 51, 15, 10, 14, 32, 6, 10, 22, 12, 14, 9, 11, 13, 25, 11, 22, 23, 28, 13, 40,
    23, 14, 18, 14, 12, 5, 27, 18, 12, 10, 15, 21, 24, 21, 11, 7, 9, 24, 14, 12, 12, 18, 14, 9,
    13, 12, 11, 14, 20, 8, 36, 37, 6, 24, 20, 28, 23, 11, 13, 21, 72, 13, 20, 17, 8, 19, 13, 14,
    17, 7, 19, 53, 17, 16, 16, 5, 23, 11, 13, 12, 9, 9, 5, 9, 29, 22, 35, 45, 48, 43, 14, 31,
    7, 10, 10, 9, 8, 18, 19, 2, 29, 176, 7, 8, 9, 4, 8, 5, 6, 5, 6, 8, 8, 3, 18, 3,
    3, 21, 26, 9, 8, 24, 14, 10, 8, 12, 15, 21, 10, 20, 14, 9, 6, 33, 22, 35, 27, 23, 35, 27,
    36, 18, 32, 31, 28, 25, 35, 33, 33, 28, 24, 29, 30, 31, 29, 35, 34, 28, 28, 27, 28, 27, 33, 31,
    18, 26, 22, 17, 19, 12, 29, 17, 18, 20, 10, 14, 17, 17, 11, 17, 16, 12, 14, 14, 16, 24, 19, 20,
    23, 25, 30, 21, 19, 21, 26, 27, 19, 31, 19, 29, 21, 25, 22, 30, 18, 31, 31, 17, 37, 36, 19, 18,
    31, 34, 18, 26, 27, 20, 30, 32, 33, 30, 32, 28, 27, 28, 34, 26, 29, 30, 26, 28, 25, 31, 24, 33,
    31, 26, 31, 31, 34, 35, 30, 27, 25, 35, 23, 26, 20, 25, 25, 16, 29, 30, 31, 22, 26, 6, 30, 13,
    25, 24, 21, 34, 16, 6, 22, 32, 9, 14, 14, 7, 25, 6, 17, 25, 18, 23, 12, 21, 13, 29, 24, 33,
    9, 20, 24, 17, 10, 22, 38, 22, 8, 31, 29, 25, 28, 28, 25, 13, 15, 22, 26, 11, 23, 15, 12, 17,
    13, 12, 21, 14, 21, 22, 11, 12, 19, 11, 25, 24, 19, 37, 25, 31, 31, 30, 34, 23, 25, 25, 23, 17,
    27, 22, 21, 21, 27, 23, 15, 18, 14, 30, 40, 10, 38, 24, 22, 17, 32, 24, 40, 44, 26, 22, 19, 32,
    21, 28, 18, 16, 18, 22, 13, 30, 5, 28, 7, 47, 39, 46, 64, 34, 22, 22, 66, 22, 22, 22, 35, 38,
    37, 9, 72, 28, 10, 27, 17, 17, 14, 27, 18, 11, 22, 25, 28, 23, 23, 8, 63, 24, 32, 14, 44, 37,
    31, 49, 27, 17, 21, 36, 26, 21, 26, 18, 32, 33, 31, 15, 38, 28, 23, 29, 49, 26, 20, 27, 31, 25,
    24, 23, 35, 21, 49, 100, 34, 30, 29, 28, 27, 27, 21, 45, 13, 64, 43, 9, 25, 5, 19, 15, 11, 16,
    14, 17, 15, 11, 15, 15, 10, 20, 27, 5, 21, 15, 16, 15, 13, 27, 14, 17, 14, 15, 21, 16, 11, 10,
    11, 16, 13, 12, 14, 14, 16, 20, 14, 14, 19, 17, 20, 19, 18, 15, 20, 15, 23, 17, 17, 10, 16, 11,
    15, 14, 23, 17, 12, 17, 14, 9, 21, 14, 17, 24, 25, 23, 17, 25, 48, 34, 29, 34, 38, 42, 30, 50,
    58, 36, 39, 28, 27, 35, 30, 34, 46, 46, 39, 51, 46, 75, 66, 20, 45, 28, 35, 41, 43, 56, 37, 38,
    50, 52, 33, 44, 37, 72, 47, 20, 80, 52, 38, 44, 39, 49, 50, 56, 62, 42, 54, 59, 35, 35, 32, 31,
    37, 43, 48, 47, 38, 71, 56, 53, 51, 25, 36, 54, 47, 71, 53, 59, 41, 42, 57, 50, 38, 31, 27, 33,
    26, 40, 42, 31, 25, 26, 47, 26, 37, 42, 15, 60, 40, 43, 49, 30, 25, 52, 28, 41, 40, 34, 28, 41,
    38, 40, 30, 35, 27, 27, 32, 44, 31, 32, 29, 31, 25, 21, 23, 25, 39, 33, 21, 36, 21, 14, 23, 33,
    27, 31, 16, 23, 21, 13, 20, 40, 13, 27, 33, 34, 31, 13, 40, 58, 24, 24, 17, 18, 18, 21, 18, 16,
    24, 15, 18, 33, 21, 13, 24, 21, 29, 31, 26, 18, 23, 22, 21, 32, 33, 24, 30, 30, 21, 23, 29, 23,
    25, 18, 10, 20, 13, 18, 28, 12, 17, 18, 20, 15, 16, 16, 25, 21, 18, 26, 17, 22, 16, 15, 15, 25,
    14, 18, 19, 16, 14, 20, 28, 13, 28, 39, 40, 29, 25, 27, 26, 18, 17, 20, 25, 25, 22, 19, 14, 21,
    22, 18, 10, 29, 24, 21, 21, 13, 15, 25, 20, 29, 22, 11, 14, 17, 17, 13, 21, 11, 19, 18, 18, 20,
    8, 21, 18, 24, 21, 15, 27, 21,
];

static VM_CATHOLIC2: &[u8] = &[
    31, 25, 24, 26, 32, 22, 24, 22, 29, 32, 32, 20, 18, 24, 21, 16, 27, 33, 38, 18, 34, 24, 20, 67,
    34, 35, 46, 22, 35, 43, 54, 33, 20, 31, 29, 43, 36, 30, 23, 23, 57, 38, 34, 34, 28, 34, 31, 22,
    33, 26, 22, 25, 22, 31, 23, 30, 29, 28, 35, 29, 10, 51, 22, 31, 27, 36, 16, 27, 25, 26, 37, 30,
    33, 18, 40, 37, 21, 43, 46, 38, 18, 35, 23, 35, 35, 38, 29, 31, 43, 38, 17, 16, 17, 35, 26, 23,
    38, 36, 24, 20, 47, 8, 59, 57, 33, 34, 16, 30, 37, 27, 24, 33, 44, 23, 55, 46, 34, 54, 34, 51,
    49, 31, 27, 89, 26, 23, 36, 35, 16, 33, 45, 41, 35, 28, 32, 22, 29, 35, 41, 30, 25, 19, 66, 23,
    31, 39, 17, 54, 42, 56, 29, 34, 13, 46, 37, 29, 49, 33, 25, 26, 20, 29, 22, 32, 31, 19, 29, 23,
    22, 20, 22, 21, 20, 23, 29, 26, 22, 19, 19, 26, 69, 28, 20, 30, 52, 29, 12, 18, 24, 17, 24, 15,
    27, 26, 35, 27, 43, 23, 24, 33, 15, 63, 10, 18, 28, 51, 9, 45, 34, 16, 33, 36, 23, 31, 24, 32,
    40, 25, 35, 57, 18, 40, 15, 25, 20, 20, 31, 13, 31, 30, 48, 25, 22, 23, 18, 22, 28, 36, 21, 22,
    12, 21, 17, 22, 27, 27, 15, 25, 23, 52, 35, 23, 58, 30, 24, 42, 16, 23, 28, 23, 44, 25, 12, 25,
    11, 31, 13, 27, 32, 39, 12, 25, 23, 29, 18, 13, 19, 27, 31, 39, 33, 37, 23, 29, 32, 44, 26, 22,
    51, 39, 25, 53, 46, 28, 20, 32, 38, 51, 66, 28, 29, 43, 33, 34, 31, 34, 34, 24, 46, 21, 43, 29,
    54, 18, 25, 27, 44, 27, 33, 20, 29, 37, 36, 20, 22, 25, 29, 38, 20, 41, 37, 37, 21, 26, 20, 37,
    20, 30, 54, 55, 24, 43, 41, 66, 40, 40, 44, 14, 47, 41, 14, 17, 29, 43, 27, 17, 19, 8, 30, 19,
    32, 31, 31, 32, 34, 21, 30, 18, 17, 17, 22, 14, 42, 22, 18, 31, 19, 23, 16, 23, 14, 19, 14, 19,
    34, 11, 37, 20, 12, 21, 27, 28, 23, 9, 27, 36, 27, 21, 33, 25, 33, 27, 23, 11, 70, 13, 24, 17,
    22, 28, 36, 15, 44, 11, 20, 38, 17, 19, 19, 73, 18, 37, 40, 36, 47, 31, 22, 14, 17, 21, 23, 19,
    17, 21, 6, 14, 19, 22, 18, 15, 16, 28, 10, 15, 24, 21, 32, 36, 14, 23, 23, 20, 20, 19, 14, 25,
    22, 23, 15, 17, 14, 14, 10, 17, 32, 13, 12, 6, 18, 19, 19, 24, 64, 70, 60, 61, 68, 63, 50, 32,
    73, 89, 74, 54, 53, 49, 41, 24, 36, 32, 40, 50, 27, 31, 42, 36, 29, 38, 38, 46, 26, 46, 39, 22,
    13, 26, 21, 27, 30, 21, 22, 35, 22, 20, 25, 28, 22, 35, 22, 16, 21, 29, 29, 34, 30, 17, 25, 14,
    14, 24, 28, 25, 31, 40, 22, 33, 37, 16, 33, 24, 41, 30, 32, 26, 17, 6, 12, 9, 9, 13, 11, 18,
    10, 21, 18, 7, 9, 6, 7, 5, 11, 15, 51, 15, 10, 14, 32, 6, 10, 22, 12, 14, 9, 11, 13, 25,
    11, 22, 23, 28, 13, 40, 23, 14, 18, 14, 12, 5, 27, 18, 12, 10, 15, 21, 24, 21, 11, 7, 9, 24,
    14, 12, 12, 18, 14, 9, 13, 12, 11, 14, 20, 8, 36, 37, 6, 24, 20, 28, 23, 11, 13, 21, 72, 13,
    20, 17, 8, 19, 13, 14, 17, 7, 19, 53, 17, 16, 16, 5, 23, 11, 13, 12, 9, 9, 5, 9, 29, 22,
    35, 45, 48, 43, 14, 31, 7, 10, 10, 9, 8, 18, 19, 2, 29, 176, 7, 8, 9, 4, 8, 5, 6, 5,
    6, 8, 8, 3, 18, 3, 3, 21, 26, 9, 8, 24, 14, 10, 8, 12, 15, 21, 10, 20, 14, 9, 6, 33,
    22, 35, 27, 23, 35, 27, 36, 18, 32, 31, 28, 25, 35, 33, 33, 28, 24, 29, 30, 31, 29, 35, 34, 28,
    28, 27, 28, 27, 33, 31, 18, 26, 22, 17, 19, 12, 29, 17, 18, 20, 10, 14, 17, 17, 11, 17, 16, 12,
    14, 14, 16, 24, 19, 20, 23, 25, 30, 21, 19, 21, 26, 27, 19, 31, 19, 29, 21, 25, 22, 30, 18, 31,
    31, 17, 37, 36, 19, 18, 31, 34, 18, 26, 27, 20, 30, 32, 33, 30, 32, 28, 27, 28, 34, 26, 29, 30,
    26, 28, 25, 31, 24, 33, 31, 26, 31, 31, 34, 35, 30, 27, 25, 35, 23, 26, 20, 25, 25, 16, 29, 30,
    31, 22, 26, 6, 30, 13, 25, 24, 21, 34, 16, 6, 22, 32, 9, 14, 14, 7, 25, 6, 17, 25, 18, 23,
    12, 21, 13, 29, 24, 33, 9, 20, 24, 17, 10, 22, 38, 22, 8, 31, 29, 25, 28, 28, 25, 13, 15, 22,
    26, 11, 23, 15, 12, 17, 13, 12, 21, 14, 21, 22, 11, 12, 19, 11, 25, 24, 19, 37, 25, 31, 31, 30,
    34, 23, 25, 25, 23, 17, 27, 22, 21, 21, 27, 23, 15, 18, 14, 30, 40, 10, 38, 24, 22, 17, 32, 24,
    40, 44, 26, 22, 19, 32, 21, 28, 18, 16, 18, 22, 13, 30, 5, 28, 7, 47, 39, 46, 64, 34, 22, 22,
    66, 22, 22, 22, 35, 38, 37, 9, 72, 28, 10, 27, 17, 17, 14, 27, 18, 11, 22, 25, 28, 23, 23, 8,
    63, 24, 32, 14, 44, 37, 31, 49, 27, 17, 21, 36, 26, 21, 26, 18, 32, 33, 31, 15, 38, 28, 23, 29,
    49, 26, 20, 27, 31, 25, 24, 23, 35, 21, 49, 100, 34, 30, 29, 28, 27, 27, 21, 45, 13, 64, 43, 9,
    25, 5, 19, 15, 11, 16, 14, 17, 15, 11, 15, 15, 10, 20, 27, 5, 21, 15, 16, 15, 13, 27, 14, 17,
    14, 15, 21, 16, 11, 10, 11, 16, 13, 12, 14, 14, 16, 20, 14, 14, 19, 17, 20, 19, 18, 15, 20, 15,
    23, 17, 17, 10, 16, 11, 15, 14, 23, 17, 12, 17, 14, 9, 21, 14, 17, 24, 25, 23, 17, 25, 48, 34,
    29, 34, 38, 42, 30, 50, 58, 36, 39, 28, 27, 35, 30, 34, 46, 46, 39, 51, 46, 75, 66, 20, 45, 28,
    35, 41, 43, 56, 37, 38, 50, 52, 33, 44, 37, 72, 47, 20, 80, 52, 38, 44, 39, 49, 50, 56, 62, 42,
    54, 59, 35, 35, 32, 31, 37, 43, 48, 47, 38, 71, 56, 53, 51, 25, 36, 54, 47, 71, 53, 59, 41, 42,
    57, 50, 38, 31, 27, 33, 26, 40, 42, 31, 25, 26, 47, 26, 37, 42, 15, 60, 40, 43, 49, 30, 25, 52,
    28, 41, 40, 34, 28, 41, 38, 40, 30, 35, 27, 27, 32, 44, 31, 32, 29, 31, 25, 21, 23, 25, 39, 33,
    21, 36, 21, 14, 23, 33, 27, 31, 16, 23, 21, 13, 20, 40, 13, 27, 33, 34, 31, 13, 40, 58, 24, 24,
    17, 18, 18, 21, 18, 16, 24, 15, 18, 33, 21, 13, 24, 21, 29, 31, 26, 18, 23, 22, 21, 32, 33, 24,
    30, 30, 21, 23, 29, 23, 25, 18, 10, 20, 13, 18, 28, 12, 17, 18, 20, 15, 16, 16, 25, 21, 18, 26,
    17, 22, 16, 15, 15, 25, 14, 18, 19, 16, 14, 20, 28, 13, 28, 39, 40, 29, 25, 27, 26, 18, 17, 20,
    25, 25, 22, 19, 14, 21, 22, 18, 10, 29, 24, 21, 21, 13, 15, 25, 20, 29, 22, 11, 14, 17, 17, 13,
    21, 11, 19, 18, 18, 20, 8, 21, 18, 24, 21, 15, 27, 21,
];

static VM_VULG: &[u8] = &[
    31, 25, 24, 26, 31, 22, 24, 22, 29, 32, 32, 20, 18, 24, 21, 16, 27, 33, 38, 18, 34, 24, 20, 67,
    34, 35, 46, 22, 35, 43, 55, 32, 20, 31, 29, 43, 36, 30, 23, 23, 57, 38, 34, 34, 28, 34, 31, 22,
    32, 25, 22, 25, 22, 31, 23, 30, 25, 32, 35, 29, 10, 51, 22, 31, 27, 36, 16, 27, 25, 26, 36, 31,
    33, 18, 40, 37, 21, 43, 46, 38, 18, 35, 23, 35, 35, 38, 29, 31, 43, 36, 17, 16, 17, 35, 19, 30,
    38, 36, 24, 20, 47, 8, 59, 57, 33, 34, 16, 30, 37, 27, 24, 33, 44, 23, 55, 45, 34, 54, 34, 51,
    49, 31, 27, 89, 26, 23, 36, 34, 15, 34, 45, 41, 50, 13, 32, 22, 30, 35, 41, 30, 25, 18, 65, 23,
    31, 39, 17, 54, 42, 56, 29, 34, 13, 46, 37, 29, 49, 33, 25, 26, 20, 29, 22, 32, 32, 18, 29, 23,
    22, 20, 22, 21, 20, 23, 30, 25, 22, 19, 19, 26, 68, 29, 20, 30, 52, 29, 12, 18, 24, 17, 25, 16,
    27, 26, 35, 27, 43, 23, 24, 33, 15, 63, 10, 18, 28, 51, 9, 43, 34, 16, 33, 36, 23, 31, 24, 32,
    40, 25, 35, 57, 18, 40, 15, 25, 20, 20, 31, 13, 31, 30, 48, 24, 22, 23, 18, 22, 28, 36, 21, 22,
    12, 21, 17, 22, 27, 27, 15, 25, 23, 52, 35, 23, 58, 30, 24, 43, 15, 23, 28, 23, 44, 25, 12, 25,
    11, 31, 13, 27, 32, 39, 12, 25, 23, 29, 18, 13, 19, 27, 31, 39, 33, 37, 23, 29, 33, 43, 26, 22,
    51, 39, 25, 53, 46, 28, 34, 18, 38, 51, 66, 28, 29, 43, 33, 34, 31, 34, 34, 24, 46, 21, 43, 29,
    54, 18, 25, 27, 44, 27, 33, 20, 29, 37, 36, 21, 21, 25, 29, 38, 20, 41, 37, 37, 21, 26, 20, 37,
    20, 30, 54, 55, 24, 43, 26, 81, 40, 40, 44, 14, 46, 40, 14, 17, 29, 43, 27, 17, 19, 7, 30, 19,
    32, 31, 31, 32, 34, 21, 30, 17, 18, 17, 22, 14, 42, 22, 18, 31, 19, 23, 16, 22, 15, 19, 14, 19,
    34, 11, 37, 20, 12, 21, 27, 28, 23, 9, 27, 36, 27, 21, 33, 25, 33, 27, 23, 11, 70, 13, 24, 17,
    22, 28, 36, 15, 44, 11, 20, 31, 23, 19, 19, 73, 18, 38, 39, 36, 46, 31, 25, 23, 25, 23, 28, 22,
    20, 24, 12, 13, 21, 22, 23, 17, 12, 18, 15, 17, 29, 21, 25, 34, 19, 20, 21, 20, 31, 18, 15, 31,
    22, 23, 15, 17, 14, 14, 10, 17, 32, 13, 12, 6, 18, 19, 19, 24, 22, 13, 26, 21, 27, 30, 21, 22,
    35, 22, 20, 25, 28, 22, 35, 23, 16, 21, 29, 29, 34, 30, 17, 25, 6, 14, 23, 28, 25, 31, 40, 22,
    33, 37, 16, 33, 24, 41, 35, 28, 25, 16, 6, 13, 9, 10, 13, 11, 18, 10, 39, 8, 9, 6, 7, 5,
    11, 15, 51, 15, 10, 14, 32, 6, 10, 22, 12, 14, 9, 11, 13, 25, 11, 22, 23, 28, 13, 40, 23, 14,
    18, 14, 12, 6, 26, 18, 12, 10, 15, 21, 23, 21, 11, 7, 9, 24, 13, 12, 12, 18, 14, 9, 13, 12,
    11, 14, 20, 8, 36, 37, 6, 24, 20, 28, 23, 11, 13, 21, 72, 13, 20, 17, 8, 19, 13, 14, 17, 7,
    19, 53, 17, 16, 16, 5, 23, 11, 13, 12, 9, 9, 5, 8, 29, 22, 35, 45, 48, 43, 14, 31, 7, 10,
    10, 9, 26, 9, 10, 2, 29, 176, 7, 8, 9, 4, 8, 5, 7, 5, 6, 8, 8, 3, 18, 3, 3, 21,
    27, 9, 8, 24, 14, 10, 8, 12, 15, 21, 10, 11, 9, 14, 9, 6, 33, 22, 35, 27, 23, 35, 27, 36,
    18, 32, 31, 28, 25, 35, 33, 33, 28, 24, 29, 30, 31, 29, 35, 34, 28, 28, 27, 28, 27, 33, 31, 18,
    26, 22, 17, 19, 11, 30, 17, 18, 20, 10, 14, 16, 17, 11, 16, 17, 12, 13, 14, 16, 25, 19, 20, 24,
    27, 30, 21, 19, 21, 27, 27, 19, 31, 19, 29, 20, 25, 20, 40, 23, 34, 36, 18, 37, 40, 22, 25, 34,
    36, 19, 32, 27, 22, 31, 31, 33, 28, 33, 31, 33, 38, 47, 36, 28, 33, 30, 35, 27, 42, 28, 33, 31,
    26, 28, 34, 39, 41, 32, 28, 26, 37, 27, 31, 23, 31, 28, 19, 31, 38, 31, 22, 26, 6, 30, 13, 25,
    22, 21, 34, 16, 6, 22, 32, 9, 14, 14, 7, 25, 6, 17, 25, 18, 23, 12, 21, 13, 29, 24, 33, 9,
    20, 24, 17, 10, 22, 38, 22, 8, 31, 29, 25, 28, 28, 26, 13, 15, 22, 26, 11, 23, 15, 12, 17, 13,
    12, 21, 14, 21, 22, 11, 12, 19, 12, 25, 24, 19, 37, 25, 31, 31, 30, 34, 22, 26, 25, 23, 17, 27,
    22, 21, 21, 27, 23, 15, 18, 14, 30, 40, 10, 38, 24, 22, 17, 32, 24, 40, 44, 26, 22, 19, 32, 20,
    28, 18, 16, 18, 22, 13, 30, 5, 28, 7, 47, 39, 46, 64, 34, 22, 22, 66, 22, 22, 22, 35, 38, 37,
    9, 72, 28, 9, 27, 17, 17, 14, 27, 18, 11, 22, 25, 28, 23, 23, 8, 63, 24, 32, 14, 49, 32, 31,
    49, 27, 17, 21, 36, 26, 21, 26, 18, 32, 33, 31, 15, 38, 28, 23, 29, 49, 26, 20, 27, 31, 25, 24,
    23, 35, 21, 49, 100, 34, 31, 28, 28, 27, 27, 21, 45, 13, 65, 42, 11, 24, 5, 19, 15, 11, 16, 14,
    17, 15, 12, 14, 15, 10, 20, 32, 21, 15, 16, 15, 13, 27, 15, 17, 14, 15, 21, 16, 11, 10, 11, 16,
    13, 12, 13, 14, 16, 20, 15, 13, 19, 17, 20, 19, 18, 15, 20, 14, 24, 21, 13, 10, 14, 11, 15, 14,
    23, 17, 12, 17, 14, 9, 21, 14, 17, 18, 6, 67, 70, 60, 61, 68, 63, 50, 32, 73, 89, 74, 54, 54,
    49, 41, 24, 36, 33, 40, 50, 27, 31, 42, 36, 29, 38, 38, 46, 26, 46, 40, 25, 23, 17, 25, 48, 34,
    29, 34, 38, 42, 30, 50, 58, 36, 39, 28, 26, 35, 30, 34, 46, 46, 39, 51, 46, 75, 66, 20, 45, 28,
    35, 40, 43, 56, 37, 39, 49, 52, 33, 44, 37, 72, 47, 20, 80, 52, 38, 44, 39, 49, 50, 56, 62, 42,
    54, 59, 35, 35, 32, 31, 37, 43, 48, 47, 38, 71, 56, 53, 51, 25, 36, 54, 47, 72, 53, 59, 41, 42,
    57, 50, 38, 31, 27, 33, 26, 40, 42, 31, 25, 26, 47, 26, 37, 42, 15, 59, 40, 43, 48, 30, 25, 52,
    27, 41, 40, 34, 28, 40, 38, 40, 30, 35, 27, 27, 32, 44, 31, 32, 29, 31, 25, 21, 23, 25, 39, 33,
    21, 36, 21, 14, 23, 33, 27, 31, 16, 23, 21, 13, 20, 40, 13, 27, 33, 34, 31, 13, 40, 58, 24, 24,
    17, 18, 18, 21, 18, 16, 24, 15, 18, 33, 21, 13, 24, 21, 29, 31, 26, 18, 23, 22, 21, 32, 33, 24,
    30, 30, 21, 23, 29, 23, 25, 18, 10, 20, 13, 18, 28, 12, 17, 18, 20, 15, 16, 16, 25, 21, 18, 26,
    17, 22, 16, 15, 15, 25, 14, 18, 19, 16, 14, 20, 28, 13, 28, 39, 40, 29, 25, 27, 26, 18, 17, 20,
    25, 25, 22, 19, 14, 21, 22, 18, 10, 29, 24, 21, 21, 13, 15, 25, 20, 29, 22, 11, 14, 17, 17, 13,
    21, 11, 19, 18, 18, 20, 8, 21, 18, 24, 21, 15, 27, 21, 15, 58, 31, 24, 63, 73, 34, 15, 97, 56,
    40, 48, 36, 52, 56, 59, 140, 63, 47, 60, 46, 51, 58, 48, 63, 78, 7, 20,
];

static VM_LXX: &[u8] = &[
    31, 25, 25, 26, 32, 23, 24, 22, 29, 32, 32, 20, 18, 24, 21, 16, 27, 33, 39, 18, 34, 24, 20, 67,
    34, 35, 46, 22, 35, 43, 55, 33, 20, 31, 29, 44, 36, 30, 23, 23, 57, 39, 34, 34, 28, 34, 31, 22,
    33, 26, 22, 25, 22, 31, 23, 30, 29, 32, 35, 29, 10, 51, 22, 31, 27, 36, 16, 27, 25, 26, 37, 31,
    33, 18, 40, 37, 21, 43, 46, 38, 18, 35, 23, 35, 35, 40, 21, 29, 23, 38, 17, 16, 17, 35, 26, 40,
    38, 36, 24, 20, 47, 8, 59, 57, 33, 34, 16, 30, 37, 27, 24, 33, 44, 23, 55, 46, 34, 54, 34, 51,
    49, 31, 27, 89, 26, 23, 36, 35, 16, 34, 45, 41, 50, 28, 32, 22, 29, 35, 41, 30, 25, 18, 65, 23,
    31, 40, 17, 54, 42, 56, 29, 34, 13, 46, 37, 29, 49, 33, 25, 26, 20, 29, 22, 32, 32, 19, 29, 23,
    22, 20, 22, 21, 20, 23, 30, 26, 24, 19, 19, 27, 69, 29, 20, 30, 52, 29, 12, 18, 24, 17, 24, 16,
    27, 26, 35, 33, 43, 23, 24, 33, 15, 64, 10, 18, 28, 54, 9, 49, 34, 16, 36, 36, 23, 31, 24, 32,
    40, 25, 35, 57, 18, 40, 15, 25, 20, 20, 31, 13, 32, 30, 48, 25, 22, 23, 18, 22, 28, 36, 21, 22,
    12, 21, 17, 22, 27, 27, 15, 25, 23, 52, 35, 23, 58, 30, 24, 43, 16, 23, 29, 23, 44, 25, 12, 25,
    11, 32, 13, 27, 32, 39, 12, 26, 23, 29, 18, 13, 19, 27, 31, 39, 33, 37, 23, 29, 33, 44, 26, 22,
    51, 41, 25, 53, 71, 39, 34, 32, 38, 51, 66, 28, 33, 44, 54, 34, 31, 34, 42, 24, 46, 21, 43, 43,
    54, 22, 25, 27, 44, 27, 35, 20, 29, 37, 36, 21, 22, 25, 29, 38, 20, 41, 37, 37, 21, 26, 20, 37,
    20, 30, 54, 55, 24, 43, 41, 81, 40, 40, 44, 14, 47, 41, 14, 17, 29, 43, 27, 17, 19, 8, 30, 19,
    32, 31, 31, 32, 34, 21, 30, 18, 18, 17, 23, 14, 42, 22, 18, 31, 19, 23, 16, 23, 15, 19, 14, 19,
    34, 11, 37, 20, 12, 21, 27, 28, 23, 9, 27, 36, 27, 21, 33, 25, 33, 31, 31, 58, 30, 24, 63, 73,
    34, 15, 96, 55, 11, 70, 13, 24, 17, 22, 28, 36, 15, 44, 11, 20, 37, 23, 19, 19, 73, 18, 38, 40,
    36, 47, 31, 22, 23, 15, 17, 22, 14, 10, 17, 35, 13, 17, 7, 30, 19, 24, 24, 16, 28, 10, 15, 24,
    21, 32, 36, 14, 23, 23, 20, 20, 19, 14, 25, 22, 14, 17, 21, 23, 19, 18, 21, 6, 14, 19, 22, 19,
    15, 64, 70, 60, 61, 68, 63, 50, 32, 73, 89, 74, 53, 54, 49, 41, 24, 36, 32, 40, 50, 27, 31, 42,
    36, 29, 38, 38, 46, 26, 46, 39, 29, 33, 30, 21, 51, 41, 23, 35, 24, 21, 26, 38, 35, 25, 29, 32,
    21, 27, 20, 27, 20, 32, 25, 24, 24, 6, 13, 9, 9, 13, 11, 18, 10, 40, 8, 9, 6, 7, 6, 11,
    15, 51, 15, 10, 14, 32, 6, 10, 22, 12, 14, 9, 11, 13, 25, 11, 22, 23, 28, 13, 40, 23, 14, 18,
    14, 12, 6, 27, 18, 12, 10, 15, 21, 23, 21, 11, 7, 9, 24, 14, 12, 12, 19, 14, 9, 13, 12, 11,
    14, 20, 8, 36, 37, 7, 24, 20, 28, 23, 11, 13, 21, 72, 13, 20, 17, 8, 19, 13, 14, 17, 7, 19,
    53, 17, 16, 16, 5, 23, 11, 13, 12, 9, 9, 5, 8, 29, 22, 36, 45, 48, 43, 14, 31, 7, 10, 10,
    9, 26, 18, 19, 2, 29, 176, 7, 8, 9, 4, 8, 5, 7, 5, 6, 8, 8, 3, 18, 3, 3, 21, 26,
    9, 8, 24, 15, 10, 8, 12, 15, 22, 10, 11, 20, 14, 9, 6, 7, 15, 35, 23, 38, 28, 23, 40, 28,
    37, 25, 33, 31, 31, 27, 36, 38, 33, 30, 24, 29, 30, 31, 31, 36, 77, 31, 29, 29, 30, 49, 35, 31,
    18, 26, 22, 17, 20, 12, 30, 17, 18, 20, 10, 14, 17, 17, 11, 16, 17, 13, 14, 15, 22, 18, 26, 21,
    27, 30, 22, 22, 35, 22, 20, 25, 28, 22, 35, 23, 16, 21, 29, 29, 34, 30, 17, 25, 6, 14, 23, 28,
    25, 31, 40, 22, 33, 37, 16, 34, 24, 41, 35, 32, 34, 22, 16, 25, 19, 20, 24, 27, 30, 21, 19, 21,
    27, 27, 19, 31, 19, 29, 21, 25, 22, 30, 18, 31, 31, 15, 37, 36, 19, 18, 31, 34, 18, 26, 27, 20,
    30, 32, 33, 31, 32, 28, 27, 28, 34, 26, 29, 30, 26, 28, 40, 31, 26, 33, 31, 26, 31, 31, 35, 35,
    30, 27, 27, 33, 24, 26, 20, 25, 25, 16, 29, 30, 8, 41, 16, 29, 22, 9, 10, 40, 20, 9, 9, 8,
    12, 10, 15, 15, 51, 14, 11, 25, 5, 19, 15, 12, 16, 14, 17, 15, 12, 15, 16, 10, 15, 16, 15, 13,
    27, 15, 17, 14, 15, 16, 13, 12, 14, 15, 16, 20, 20, 32, 21, 21, 21, 17, 11, 10, 11, 15, 14, 19,
    17, 20, 19, 18, 15, 21, 15, 24, 21, 17, 11, 14, 11, 15, 14, 23, 17, 12, 17, 14, 9, 21, 14, 17,
    24, 6, 31, 22, 26, 6, 30, 13, 25, 23, 21, 34, 16, 6, 22, 32, 9, 14, 14, 7, 25, 6, 17, 25,
    18, 23, 12, 21, 13, 29, 24, 33, 9, 20, 24, 17, 10, 22, 38, 22, 8, 31, 29, 25, 28, 28, 26, 13,
    15, 22, 26, 11, 23, 15, 12, 17, 13, 12, 21, 14, 21, 22, 11, 12, 20, 12, 25, 24, 19, 37, 25, 31,
    31, 30, 34, 23, 26, 25, 23, 17, 27, 22, 21, 21, 27, 23, 15, 18, 14, 30, 42, 10, 39, 28, 46, 64,
    31, 33, 47, 44, 24, 22, 19, 32, 24, 40, 44, 26, 22, 22, 32, 30, 28, 28, 16, 44, 38, 46, 63, 34,
    22, 35, 38, 37, 9, 22, 22, 66, 22, 22, 73, 28, 13, 27, 17, 17, 14, 27, 18, 11, 22, 25, 28, 23,
    23, 8, 63, 24, 32, 14, 49, 37, 31, 49, 27, 17, 21, 36, 26, 21, 26, 18, 32, 33, 31, 15, 38, 28,
    23, 29, 49, 26, 20, 27, 31, 25, 24, 23, 35, 68, 64, 21, 49, 100, 37, 31, 29, 28, 27, 27, 21, 45,
    13, 42, 9, 3, 1, 1, 10, 8, 6, 4, 11, 22, 2, 6, 10, 25, 12, 4, 8, 16, 3, 8, 10, 14,
    4, 6, 7, 6, 5, 3, 2, 3, 3, 6, 4, 3, 1, 4, 6, 6, 14, 10, 9, 3, 4, 1, 6, 8,
    4, 10, 4, 5, 5, 9, 7, 10, 4, 8, 3, 6, 3, 25, 13, 16, 12, 2, 12, 3, 13, 5, 30, 4,
    17, 37, 8, 17, 9, 14, 9, 17, 6, 8, 10, 20, 11, 6, 10, 6, 4, 3, 77, 43, 19, 17, 14, 11,
    7, 8, 10, 16, 16, 13, 9, 11, 15, 13, 2, 19, 3, 15, 19, 43, 10, 20, 20, 19, 45, 88, 79, 88,
    55, 32, 79, 46, 88, 25, 23, 17, 25, 48, 34, 29, 34, 38, 42, 30, 50, 58, 36, 39, 28, 27, 35, 30,
    34, 46, 46, 39, 51, 46, 75, 66, 20, 45, 28, 35, 41, 43, 56, 37, 38, 50, 52, 33, 44, 37, 72, 47,
    20, 80, 52, 38, 44, 39, 49, 50, 56, 62, 42, 54, 59, 35, 35, 32, 31, 37, 43, 48, 47, 38, 71, 56,
    53, 52, 25, 36, 54, 47, 71, 53, 59, 41, 42, 57, 50, 38, 31, 27, 33, 26, 40, 42, 31, 25, 26, 47,
    26, 37, 42, 15, 60, 40, 43, 48, 30, 25, 52, 28, 41, 40, 34, 28, 41, 38, 40, 30, 35, 27, 27, 32,
    44, 31, 32, 29, 31, 25, 21, 23, 25, 39, 33, 21, 36, 21, 14, 26, 33, 27, 31, 16, 23, 21, 13, 20,
    40, 13, 27, 33, 34, 31, 13, 40, 58, 24, 24, 17, 18, 18, 21, 18, 16, 24, 15, 18, 33, 21, 14, 24,
    21, 29, 31, 26, 18, 23, 22, 21, 32, 33, 24, 30, 30, 21, 23, 29, 23, 25, 18, 10, 20, 13, 18, 28,
    12, 17, 18, 20, 15, 16, 16, 25, 21, 18, 26, 17, 22, 16, 15, 15, 25, 14, 18, 19, 16, 14, 20, 28,
    13, 28, 39, 40, 29, 25, 27, 26, 18, 17, 20, 25, 25, 22, 19, 14, 21, 22, 18, 10, 29, 24, 21, 21,
    13, 15, 25, 20, 29, 22, 11, 14, 17, 17, 13, 21, 11, 19, 18, 18, 20, 9, 21, 18, 24, 21, 15, 27,
    21,
];

static VM_ORTHODOX: &[u8] = &[
    31, 25, 25, 26, 32, 23, 24, 22, 29, 32, 32, 20, 18, 24, 21, 16, 27, 33, 39, 18, 34, 24, 20, 67,
    34, 35, 46, 22, 35, 43, 55, 33, 20, 31, 29, 44, 36, 30, 23, 23, 57, 39, 34, 34, 28, 34, 31, 22,
    33, 26, 22, 25, 22, 31, 23, 30, 29, 32, 35, 29, 10, 51, 22, 31, 27, 36, 16, 27, 25, 26, 37, 31,
    33, 18, 40, 37, 21, 43, 46, 38, 18, 35, 23, 35, 35, 40, 21, 29, 23, 38, 17, 16, 17, 35, 26, 40,
    38, 36, 24, 20, 47, 8, 59, 57, 33, 34, 16, 30, 37, 27, 24, 33, 44, 23, 55, 46, 34, 54, 34, 51,
    49, 31, 27, 89, 26, 23, 36, 35, 16, 34, 45, 41, 50, 28, 32, 22, 29, 35, 41, 30, 25, 18, 65, 23,
    31, 40, 17, 54, 42, 56, 29, 34, 13, 46, 37, 29, 49, 33, 25, 26, 20, 29, 22, 32, 32, 19, 29, 23,
    22, 20, 22, 21, 20, 23, 30, 26, 24, 19, 19, 27, 69, 29, 20, 30, 52, 29, 12, 18, 24, 17, 24, 16,
    27, 26, 35, 33, 43, 23, 24, 33, 15, 64, 10, 18, 28, 54, 9, 49, 34, 16, 36, 36, 23, 31, 24, 32,
    40, 25, 35, 57, 18, 40, 15, 25, 20, 20, 31, 13, 32, 30, 48, 25, 22, 23, 18, 22, 28, 36, 21, 22,
    12, 21, 17, 22, 27, 27, 15, 25, 23, 52, 35, 23, 58, 30, 24, 43, 16, 23, 29, 23, 44, 25, 12, 25,
    11, 32, 13, 27, 32, 39, 12, 26, 23, 29, 18, 13, 19, 27, 31, 39, 33, 37, 23, 29, 33, 44, 26, 22,
    51, 41, 25, 53, 71, 39, 34, 32, 38, 51, 66, 28, 33, 44, 54, 34, 31, 34, 42, 24, 46, 21, 43, 43,
    54, 22, 25, 27, 44, 27, 35, 20, 29, 37, 36, 21, 22, 25, 29, 38, 20, 41, 37, 37, 21, 26, 20, 37,
    20, 30, 54, 55, 24, 43, 41, 81, 40, 40, 44, 14, 47, 41, 14, 17, 29, 43, 27, 17, 19, 8, 30, 19,
    32, 31, 31, 32, 34, 21, 30, 18, 18, 17, 23, 14, 42, 22, 18, 31, 19, 23, 16, 23, 15, 19, 14, 19,
    34, 11, 37, 20, 12, 21, 27, 28, 23, 9, 27, 36, 27, 21, 33, 25, 33, 31, 31, 58, 30, 24, 63, 73,
    34, 15, 96, 55, 11, 70, 13, 24, 17, 22, 28, 36, 15, 44, 11, 20, 37, 23, 19, 19, 73, 18, 38, 40,
    36, 47, 31, 22, 14, 17, 21, 23, 19, 18, 21, 6, 14, 19, 22, 19, 15, 16, 28, 10, 15, 24, 21, 32,
    36, 14, 23, 23, 20, 20, 19, 14, 25, 22, 23, 15, 17, 22, 14, 10, 17, 35, 13, 17, 7, 30, 19, 24,
    24, 64, 70, 60, 61, 68, 63, 50, 32, 73, 89, 74, 53, 54, 49, 41, 24, 36, 32, 40, 50, 27, 31, 42,
    36, 29, 38, 38, 46, 26, 46, 39, 29, 33, 30, 21, 51, 41, 23, 6, 13, 9, 9, 13, 11, 18, 10, 40,
    8, 9, 6, 7, 6, 11, 15, 51, 15, 10, 14, 32, 6, 10, 22, 12, 14, 9, 11, 13, 25, 11, 22, 23,
    28, 13, 40, 23, 14, 18, 14, 12, 6, 27, 18, 12, 10, 15, 21, 23, 21, 11, 7, 9, 24, 14, 12, 12,
    19, 14, 9, 13, 12, 11, 14, 20, 8, 36, 37, 7, 24, 20, 28, 23, 11, 13, 21, 72, 13, 20, 17, 8,
    19, 13, 14, 17, 7, 19, 53, 17, 16, 16, 5, 23, 11, 13, 12, 9, 9, 5, 8, 29, 22, 36, 45, 48,
    43, 14, 31, 7, 10, 10, 9, 26, 18, 19, 2, 29, 176, 7, 8, 9, 4, 8, 5, 7, 5, 6, 8, 8,
    3, 18, 3, 3, 21, 26, 9, 8, 24, 15, 10, 8, 12, 15, 22, 10, 11, 20, 14, 9, 6, 7, 15, 22,
    18, 26, 21, 27, 30, 22, 22, 35, 22, 20, 25, 28, 22, 35, 23, 16, 21, 29, 29, 34, 30, 17, 25, 6,
    14, 23, 28, 25, 31, 40, 22, 33, 37, 16, 34, 24, 41, 35, 32, 34, 22, 35, 23, 38, 28, 23, 40, 28,
    37, 25, 33, 31, 31, 27, 36, 38, 33, 30, 24, 29, 30, 31, 31, 36, 77, 31, 29, 29, 30, 49, 35, 31,
    18, 26, 22, 17, 20, 12, 30, 17, 18, 20, 10, 14, 17, 17, 11, 16, 17, 13, 14, 15, 16, 25, 19, 20,
    24, 27, 30, 21, 19, 21, 27, 27, 19, 31, 19, 29, 21, 25, 22, 30, 18, 31, 31, 15, 37, 36, 19, 18,
    31, 34, 18, 26, 27, 20, 30, 32, 33, 31, 32, 28, 27, 28, 34, 26, 29, 30, 26, 28, 40, 31, 26, 33,
    31, 26, 31, 31, 35, 35, 30, 27, 27, 33, 24, 26, 20, 25, 25, 16, 29, 30, 11, 25, 5, 19, 15, 12,
    16, 14, 17, 15, 12, 15, 16, 10, 15, 16, 15, 13, 27, 15, 17, 14, 15, 16, 13, 12, 14, 15, 16, 20,
    20, 32, 21, 21, 21, 17, 11, 10, 11, 15, 14, 19, 17, 20, 19, 18, 15, 21, 15, 24, 21, 17, 11, 14,
    11, 15, 14, 23, 17, 12, 17, 14, 9, 21, 14, 17, 24, 6, 31, 22, 26, 6, 30, 13, 25, 23, 21, 34,
    16, 6, 22, 32, 9, 14, 14, 7, 25, 6, 17, 25, 18, 23, 12, 21, 13, 29, 24, 33, 9, 20, 24, 17,
    10, 22, 38, 22, 8, 31, 29, 25, 28, 28, 26, 13, 15, 22, 26, 11, 23, 15, 12, 17, 13, 12, 21, 14,
    21, 22, 11, 12, 20, 12, 25, 24, 19, 37, 25, 31, 31, 30, 34, 23, 26, 25, 23, 17, 27, 22, 21, 21,
    27, 23, 15, 18, 14, 30, 42, 10, 39, 28, 46, 64, 31, 33, 47, 44, 24, 22, 19, 32, 24, 40, 44, 26,
    22, 22, 32, 30, 28, 28, 16, 44, 38, 46, 63, 34, 22, 35, 38, 37, 9, 22, 22, 66, 22, 22, 73, 28,
    13, 27, 17, 17, 14, 27, 18, 11, 22, 25, 28, 23, 23, 8, 63, 24, 32, 14, 49, 37, 31, 49, 27, 17,
    21, 36, 26, 21, 26, 18, 32, 33, 31, 15, 38, 28, 23, 29, 49, 26, 20, 27, 31, 25, 24, 23, 35, 64,
    21, 49, 100, 37, 31, 29, 28, 27, 27, 21, 45, 13, 42, 35, 24, 21, 26, 38, 35, 25, 29, 32, 21, 27,
    20, 27, 20, 32, 25, 24, 24, 25, 23, 17, 25, 48, 34, 29, 34, 38, 42, 30, 50, 58, 36, 39, 28, 27,
    35, 30, 34, 46, 46, 39, 51, 46, 75, 66, 20, 45, 28, 35, 41, 43, 56, 37, 38, 50, 52, 33, 44, 37,
    72, 47, 20, 80, 52, 38, 44, 39, 49, 50, 56, 62, 42, 54, 59, 35, 35, 32, 31, 37, 43, 48, 47, 38,
    71, 56, 53, 52, 25, 36, 54, 47, 71, 53, 59, 41, 42, 57, 50, 38, 31, 27, 33, 26, 40, 42, 31, 25,
    26, 47, 26, 37, 42, 15, 60, 40, 43, 48, 30, 25, 52, 28, 41, 40, 34, 28, 41, 38, 40, 30, 35, 27,
    27, 32, 44, 31, 32, 29, 31, 25, 21, 23, 25, 39, 33, 21, 36, 21, 14, 26, 33, 27, 31, 16, 23, 21,
    13, 20, 40, 13, 27, 33, 34, 31, 13, 40, 58, 24, 24, 17, 18, 18, 21, 18, 16, 24, 15, 18, 33, 21,
    14, 24, 21, 29, 31, 26, 18, 23, 22, 21, 32, 33, 24, 30, 30, 21, 23, 29, 23, 25, 18, 10, 20, 13,
    18, 28, 12, 17, 18, 20, 15, 16, 16, 25, 21, 18, 26, 17, 22, 16, 15, 15, 25, 14, 18, 19, 16, 14,
    20, 28, 13, 28, 39, 40, 29, 25, 27, 26, 18, 17, 20, 25, 25, 22, 19, 14, 21, 22, 18, 10, 29, 24,
    21, 21, 13, 15, 25, 20, 29, 22, 11, 14, 17, 17, 13, 21, 11, 19, 18, 18, 20, 9, 21, 18, 24, 21,
    15, 27, 21,
];

static VM_SYNODAL: &[u8] = &[
    31, 25, 24, 26, 32, 22, 24, 22, 29, 32, 32, 20, 18, 24, 21, 16, 27, 33, 38, 18, 34, 24, 20, 67,
    34, 35, 46, 22, 35, 43, 55, 32, 20, 31, 29, 43, 36, 30, 23, 23, 57, 38, 34, 34, 28, 34, 31, 22,
    33, 26, 22, 25, 22, 31, 23, 30, 25, 32, 35, 29, 10, 51, 22, 31, 27, 36, 16, 27, 25, 26, 36, 31,
    33, 18, 40, 37, 21, 43, 46, 38, 18, 35, 23, 35, 35, 38, 29, 31, 43, 38, 17, 16, 17, 35, 19, 30,
    38, 36, 24, 20, 47, 8, 59, 56, 33, 34, 16, 30, 37, 27, 24, 33, 44, 23, 55, 46, 34, 54, 34, 51,
    49, 31, 27, 89, 26, 23, 36, 35, 15, 34, 45, 41, 50, 13, 32, 22, 29, 35, 41, 30, 25, 18, 65, 23,
    31, 39, 17, 54, 42, 56, 29, 34, 13, 46, 37, 29, 49, 33, 25, 26, 20, 29, 22, 32, 32, 18, 29, 23,
    22, 20, 22, 21, 20, 23, 30, 25, 22, 19, 19, 26, 68, 29, 20, 30, 52, 29, 12, 18, 24, 17, 24, 16,
    26, 26, 35, 27, 43, 23, 24, 33, 15, 63, 10, 18, 28, 51, 9, 45, 34, 16, 36, 36, 23, 31, 24, 31,
    40, 25, 35, 57, 18, 40, 15, 25, 20, 20, 31, 13, 31, 30, 48, 25, 22, 23, 18, 22, 28, 36, 21, 22,
    12, 21, 17, 22, 27, 27, 15, 25, 23, 52, 35, 23, 58, 30, 24, 43, 15, 23, 28, 23, 44, 25, 12, 25,
    11, 31, 13, 27, 32, 39, 12, 25, 23, 29, 18, 13, 19, 27, 31, 39, 33, 37, 23, 29, 33, 43, 26, 22,
    51, 39, 25, 53, 46, 28, 34, 18, 38, 51, 66, 28, 29, 43, 33, 34, 31, 34, 34, 24, 46, 21, 43, 29,
    53, 18, 25, 27, 44, 27, 33, 20, 29, 37, 36, 21, 21, 25, 29, 38, 20, 41, 37, 37, 21, 26, 20, 37,
    20, 30, 54, 55, 24, 43, 26, 81, 40, 40, 44, 14, 47, 40, 14, 17, 29, 43, 27, 17, 19, 8, 30, 19,
    32, 31, 31, 32, 34, 21, 30, 17, 18, 17, 22, 14, 42, 22, 18, 31, 19, 23, 16, 22, 15, 19, 14, 19,
    34, 11, 37, 20, 12, 21, 27, 28, 23, 9, 27, 36, 27, 21, 33, 25, 33, 27, 23, 12, 11, 70, 13, 24,
    17, 22, 28, 36, 15, 44, 11, 20, 32, 23, 19, 19, 73, 18, 38, 39, 36, 47, 31, 58, 31, 24, 63, 70,
    34, 15, 92, 55, 22, 14, 17, 21, 22, 18, 17, 21, 6, 13, 18, 22, 18, 15, 16, 28, 10, 15, 24, 21,
    32, 36, 14, 23, 23, 20, 20, 19, 14, 25, 22, 23, 15, 17, 14, 14, 10, 17, 32, 3, 22, 13, 26, 21,
    27, 30, 21, 22, 35, 22, 20, 25, 28, 22, 35, 22, 16, 21, 29, 29, 34, 30, 17, 25, 6, 14, 23, 28,
    25, 31, 40, 22, 33, 37, 16, 33, 24, 41, 35, 27, 26, 17, 6, 12, 9, 9, 13, 11, 18, 10, 39, 7,
    9, 6, 7, 5, 11, 15, 51, 15, 10, 14, 32, 6, 10, 22, 12, 14, 9, 11, 13, 25, 11, 22, 23, 28,
    13, 40, 23, 14, 18, 14, 12, 5, 27, 18, 12, 10, 15, 21, 23, 21, 11, 7, 9, 24, 14, 12, 12, 18,
    14, 9, 13, 12, 11, 14, 20, 8, 36, 37, 6, 24, 20, 28, 23, 11, 13, 21, 72, 13, 20, 17, 8, 19,
    13, 14, 17, 7, 19, 53, 17, 16, 16, 5, 23, 11, 13, 12, 9, 9, 5, 8, 29, 22, 35, 45, 48, 43,
    14, 31, 7, 10, 10, 9, 26, 9, 10, 2, 29, 176, 7, 8, 9, 4, 8, 5, 6, 5, 6, 8, 8, 3,
    18, 3, 3, 21, 26, 9, 8, 24, 14, 10, 7, 12, 15, 21, 10, 11, 9, 14, 9, 6, 7, 33, 22, 35,
    29, 23, 35, 27, 36, 18, 32, 31, 28, 26, 35, 33, 33, 28, 25, 29, 30, 31, 29, 35, 34, 28, 28, 27,
    28, 27, 33, 31, 18, 26, 22, 17, 19, 12, 29, 17, 18, 20, 10, 14, 16, 17, 11, 16, 16, 12, 14, 14,
    16, 24, 19, 20, 24, 27, 30, 21, 19, 21, 27, 28, 19, 31, 19, 29, 20, 25, 21, 30, 18, 31, 35, 18,
    37, 39, 22, 23, 34, 34, 18, 32, 27, 20, 31, 31, 33, 28, 31, 31, 31, 37, 37, 29, 27, 33, 30, 31,
    27, 37, 25, 33, 26, 23, 29, 34, 39, 42, 32, 29, 26, 36, 27, 31, 23, 31, 28, 18, 31, 38, 31, 22,
    25, 6, 30, 13, 25, 22, 21, 34, 16, 6, 22, 32, 9, 14, 14, 7, 25, 6, 17, 25, 18, 23, 12, 21,
    13, 29, 24, 33, 9, 20, 24, 17, 10, 22, 38, 22, 8, 31, 29, 25, 28, 28, 25, 13, 15, 22, 26, 11,
    23, 15, 12, 17, 13, 12, 21, 14, 21, 22, 11, 12, 19, 12, 25, 24, 19, 37, 25, 31, 31, 30, 34, 22,
    26, 25, 23, 17, 27, 22, 21, 21, 27, 23, 15, 18, 14, 30, 40, 10, 38, 24, 22, 17, 32, 24, 40, 44,
    26, 22, 19, 32, 21, 28, 18, 16, 18, 22, 13, 30, 5, 28, 7, 47, 39, 46, 64, 34, 22, 22, 66, 22,
    22, 72, 22, 35, 38, 37, 9, 28, 10, 27, 17, 17, 14, 27, 18, 11, 22, 25, 28, 23, 23, 8, 63, 24,
    32, 14, 49, 32, 31, 49, 27, 17, 21, 36, 26, 21, 26, 18, 32, 33, 31, 15, 38, 28, 23, 29, 49, 26,
    20, 27, 31, 25, 24, 23, 35, 21, 49, 100, 34, 31, 28, 28, 27, 27, 21, 45, 13, 64, 42, 11, 23, 5,
    19, 15, 11, 16, 14, 17, 15, 12, 14, 15, 10, 20, 32, 21, 15, 16, 15, 13, 27, 14, 17, 14, 15, 21,
    16, 11, 10, 11, 16, 13, 12, 13, 15, 16, 20, 15, 13, 19, 17, 20, 19, 18, 15, 20, 15, 23, 21, 13,
    10, 14, 11, 15, 14, 23, 17, 12, 17, 14, 9, 21, 14, 17, 18, 6, 64, 70, 60, 61, 68, 63, 50, 32,
    73, 89, 74, 53, 53, 49, 41, 24, 36, 33, 40, 50, 27, 31, 42, 36, 29, 38, 38, 45, 26, 46, 39, 25,
    24, 22, 16, 36, 37, 20, 40, 48, 36, 52, 56, 59, 70, 63, 47, 60, 46, 51, 58, 48, 63, 78, 25, 23,
    17, 25, 48, 34, 29, 34, 38, 42, 30, 50, 58, 36, 39, 28, 27, 35, 30, 34, 46, 46, 39, 51, 46, 75,
    66, 20, 45, 28, 35, 41, 43, 56, 37, 38, 50, 52, 33, 44, 37, 72, 47, 20, 80, 52, 38, 44, 39, 49,
    50, 56, 62, 42, 54, 59, 35, 35, 32, 31, 37, 43, 48, 47, 38, 71, 56, 53, 51, 25, 36, 54, 47, 71,
    53, 59, 41, 42, 57, 50, 38, 31, 27, 33, 26, 40, 42, 31, 25, 26, 47, 26, 37, 42, 15, 60, 40, 43,
    48, 30, 25, 52, 28, 41, 40, 34, 28, 40, 38, 40, 30, 35, 27, 27, 32, 44, 31, 27, 26, 18, 17, 20,
    25, 25, 22, 19, 14, 21, 22, 18, 10, 29, 24, 21, 21, 13, 15, 25, 32, 29, 31, 25, 21, 23, 25, 39,
    33, 21, 36, 21, 14, 26, 33, 24, 31, 16, 23, 21, 13, 20, 40, 13, 27, 33, 34, 31, 13, 40, 58, 24,
    24, 17, 18, 18, 21, 18, 16, 24, 15, 18, 32, 21, 13, 24, 21, 29, 31, 26, 18, 23, 22, 21, 32, 33,
    24, 30, 30, 21, 23, 29, 23, 25, 18, 10, 20, 13, 18, 28, 12, 17, 18, 20, 15, 16, 16, 25, 21, 18,
    26, 17, 22, 16, 15, 15, 25, 14, 18, 19, 16, 14, 20, 28, 13, 28, 39, 40, 29, 25, 20, 29, 22, 11,
    14, 17, 17, 13, 21, 11, 19, 17, 18, 20, 8, 21, 18, 24, 21, 15, 27, 21,
];

static VM_SYNODAL_PROT: &[u8] = &[
    31, 25, 24, 26, 32, 22, 24, 22, 29, 32, 32, 20, 18, 24, 21, 16, 27, 33, 38, 18, 34, 24, 20, 67,
    34, 35, 46, 22, 35, 43, 55, 32, 20, 31, 29, 43, 36, 30, 23, 23, 57, 38, 34, 34, 28, 34, 31, 22,
    33, 26, 22, 25, 22, 31, 23, 30, 25, 32, 35, 29, 10, 51, 22, 31, 27, 36, 16, 27, 25, 26, 36, 31,
    33, 18, 40, 37, 21, 43, 46, 38, 18, 35, 23, 35, 35, 38, 29, 31, 43, 38, 17, 16, 17, 35, 19, 30,
    38, 36, 24, 20, 47, 8, 59, 56, 33, 34, 16, 30, 37, 27, 24, 33, 44, 23, 55, 46, 34, 54, 34, 51,
    49, 31, 27, 89, 26, 23, 36, 35, 15, 34, 45, 41, 50, 13, 32, 22, 29, 35, 41, 30, 25, 18, 65, 23,
    31, 39, 17, 54, 42, 56, 29, 34, 13, 46, 37, 29, 49, 33, 25, 26, 20, 29, 22, 32, 32, 18, 29, 23,
    22, 20, 22, 21, 20, 23, 30, 25, 22, 19, 19, 26, 68, 29, 20, 30, 52, 29, 12, 18, 24, 17, 24, 16,
    26, 26, 35, 27, 43, 23, 24, 33, 15, 63, 10, 18, 28, 51, 9, 45, 34, 16, 33, 36, 23, 31, 24, 31,
    40, 25, 35, 57, 18, 40, 15, 25, 20, 20, 31, 13, 31, 30, 48, 25, 22, 23, 18, 22, 28, 36, 21, 22,
    12, 21, 17, 22, 27, 27, 15, 25, 23, 52, 35, 23, 58, 30, 24, 43, 15, 23, 28, 23, 44, 25, 12, 25,
    11, 31, 13, 27, 32, 39, 12, 25, 23, 29, 18, 13, 19, 27, 31, 39, 33, 37, 23, 29, 33, 43, 26, 22,
    51, 39, 25, 53, 46, 28, 34, 18, 38, 51, 66, 28, 29, 43, 33, 34, 31, 34, 34, 24, 46, 21, 43, 29,
    53, 18, 25, 27, 44, 27, 33, 20, 29, 37, 36, 21, 21, 25, 29, 38, 20, 41, 37, 37, 21, 26, 20, 37,
    20, 30, 54, 55, 24, 43, 26, 81, 40, 40, 44, 14, 47, 40, 14, 17, 29, 43, 27, 17, 19, 8, 30, 19,
    32, 31, 31, 32, 34, 21, 30, 17, 18, 17, 22, 14, 42, 22, 18, 31, 19, 23, 16, 22, 15, 19, 14, 19,
    34, 11, 37, 20, 12, 21, 27, 28, 23, 9, 27, 36, 27, 21, 33, 25, 33, 27, 23, 11, 70, 13, 24, 17,
    22, 28, 36, 15, 44, 11, 20, 32, 23, 19, 19, 73, 18, 38, 39, 36, 47, 31, 22, 23, 15, 17, 14, 14,
    10, 17, 32, 3, 22, 13, 26, 21, 27, 30, 21, 22, 35, 22, 20, 25, 28, 22, 35, 22, 16, 21, 29, 29,
    34, 30, 17, 25, 6, 14, 23, 28, 25, 31, 40, 22, 33, 37, 16, 33, 24, 41, 35, 27, 26, 17, 6, 12,
    9, 9, 13, 11, 18, 10, 39, 7, 9, 6, 7, 5, 11, 15, 51, 15, 10, 14, 32, 6, 10, 22, 12, 14,
    9, 11, 13, 25, 11, 22, 23, 28, 13, 40, 23, 14, 18, 14, 12, 5, 27, 18, 12, 10, 15, 21, 23, 21,
    11, 7, 9, 24, 14, 12, 12, 18, 14, 9, 13, 12, 11, 14, 20, 8, 36, 37, 6, 24, 20, 28, 23, 11,
    13, 21, 72, 13, 20, 17, 8, 19, 13, 14, 17, 7, 19, 53, 17, 16, 16, 5, 23, 11, 13, 12, 9, 9,
    5, 8, 29, 22, 35, 45, 48, 43, 14, 31, 7, 10, 10, 9, 26, 9, 10, 2, 29, 176, 7, 8, 9, 4,
    8, 5, 6, 5, 6, 8, 8, 3, 18, 3, 3, 21, 26, 9, 8, 24, 14, 10, 7, 12, 15, 21, 10, 11,
    9, 14, 9, 6, 33, 22, 35, 27, 23, 35, 27, 36, 18, 32, 31, 28, 25, 35, 33, 33, 28, 24, 29, 30,
    31, 29, 35, 34, 28, 28, 27, 28, 27, 33, 31, 18, 26, 22, 17, 19, 12, 29, 17, 18, 20, 10, 14, 16,
    17, 11, 16, 16, 12, 14, 14, 31, 22, 25, 6, 30, 13, 25, 22, 21, 34, 16, 6, 22, 32, 9, 14, 14,
    7, 25, 6, 17, 25, 18, 23, 12, 21, 13, 29, 24, 33, 9, 20, 24, 17, 10, 22, 38, 22, 8, 31, 29,
    25, 28, 28, 25, 13, 15, 22, 26, 11, 23, 15, 12, 17, 13, 12, 21, 14, 21, 22, 11, 12, 19, 12, 25,
    24, 19, 37, 25, 31, 31, 30, 34, 22, 26, 25, 23, 17, 27, 22, 21, 21, 27, 23, 15, 18, 14, 30, 40,
    10, 38, 24, 22, 17, 32, 24, 40, 44, 26, 22, 19, 32, 21, 28, 18, 16, 18, 22, 13, 30, 5, 28, 7,
    47, 39, 46, 64, 34, 22, 22, 66, 22, 22, 28, 10, 27, 17, 17, 14, 27, 18, 11, 22, 25, 28, 23, 23,
    8, 63, 24, 32, 14, 49, 32, 31, 49, 27, 17, 21, 36, 26, 21, 26, 18, 32, 33, 31, 15, 38, 28, 23,
    29, 49, 26, 20, 27, 31, 25, 24, 23, 35, 21, 49, 33, 34, 31, 28, 28, 27, 27, 21, 45, 13, 11, 23,
    5, 19, 15, 11, 16, 14, 17, 15, 12, 14, 15, 10, 20, 32, 21, 15, 16, 15, 13, 27, 14, 17, 14, 15,
    21, 16, 11, 10, 11, 16, 13, 12, 13, 15, 16, 20, 15, 13, 19, 17, 20, 19, 18, 15, 20, 15, 23, 21,
    13, 10, 14, 11, 15, 14, 23, 17, 12, 17, 14, 9, 21, 14, 17, 18, 6, 25, 23, 17, 25, 48, 34, 29,
    34, 38, 42, 30, 50, 58, 36, 39, 28, 27, 35, 30, 34, 46, 46, 39, 51, 46, 75, 66, 20, 45, 28, 35,
    41, 43, 56, 37, 38, 50, 52, 33, 44, 37, 72, 47, 20, 80, 52, 38, 44, 39, 49, 50, 56, 62, 42, 54,
    59, 35, 35, 32, 31, 37, 43, 48, 47, 38, 71, 56, 53, 51, 25, 36, 54, 47, 71, 53, 59, 41, 42, 57,
    50, 38, 31, 27, 33, 26, 40, 42, 31, 25, 26, 47, 26, 37, 42, 15, 60, 40, 43, 48, 30, 25, 52, 28,
    41, 40, 34, 28, 40, 38, 40, 30, 35, 27, 27, 32, 44, 31, 27, 26, 18, 17, 20, 25, 25, 22, 19, 14,
    21, 22, 18, 10, 29, 24, 21, 21, 13, 15, 25, 32, 29, 31, 25, 21, 23, 25, 39, 33, 21, 36, 21, 14,
    26, 33, 24, 31, 16, 23, 21, 13, 20, 40, 13, 27, 33, 34, 31, 13, 40, 58, 24, 24, 17, 18, 18, 21,
    18, 16, 24, 15, 18, 32, 21, 13, 24, 21, 29, 31, 26, 18, 23, 22, 21, 32, 33, 24, 30, 30, 21, 23,
    29, 23, 25, 18, 10, 20, 13, 18, 28, 12, 17, 18, 20, 15, 16, 16, 25, 21, 18, 26, 17, 22, 16, 15,
    15, 25, 14, 18, 19, 16, 14, 20, 28, 13, 28, 39, 40, 29, 25, 20, 29, 22, 11, 14, 17, 17, 13, 21,
    11, 19, 17, 18, 20, 8, 21, 18, 24, 21, 15, 27, 21,
];

static VM_LUTHER: &[u8] = &[
    31, 25, 24, 26, 32, 22, 24, 22, 29, 32, 32, 20, 18, 24, 21, 16, 27, 33, 38, 18, 34, 24, 20, 67,
    34, 35, 46, 22, 35, 43, 54, 33, 20, 31, 29, 43, 36, 30, 23, 23, 57, 38, 34, 34, 28, 34, 31, 22,
    33, 26, 22, 25, 22, 31, 23, 30, 29, 28, 35, 29, 10, 51, 22, 31, 27, 36, 16, 27, 25, 26, 37, 30,
    33, 18, 40, 37, 21, 43, 46, 38, 18, 35, 23, 35, 35, 38, 29, 31, 43, 38, 17, 16, 17, 35, 26, 23,
    38, 36, 24, 20, 47, 8, 59, 57, 33, 34, 16, 30, 37, 27, 24, 33, 44, 23, 55, 46, 34, 54, 34, 51,
    49, 31, 27, 89, 26, 23, 36, 35, 16, 33, 45, 41, 35, 28, 32, 22, 29, 35, 41, 30, 25, 19, 65, 23,
    31, 39, 17, 54, 42, 56, 29, 34, 13, 46, 37, 29, 49, 33, 25, 26, 20, 29, 22, 32, 31, 19, 29, 23,
    22, 20, 22, 21, 20, 23, 29, 26, 22, 19, 19, 26, 69, 28, 20, 30, 52, 29, 12, 18, 24, 17, 24, 15,
    27, 26, 35, 27, 43, 23, 24, 33, 15, 63, 10, 18, 28, 51, 9, 45, 34, 16, 33, 36, 23, 31, 24, 31,
    40, 25, 35, 57, 18, 40, 15, 25, 20, 20, 31, 13, 31, 30, 48, 25, 22, 23, 18, 22, 28, 36, 21, 22,
    12, 21, 17, 22, 27, 27, 15, 25, 23, 52, 35, 23, 58, 30, 24, 42, 16, 23, 28, 23, 44, 25, 12, 25,
    11, 31, 13, 27, 32, 39, 12, 25, 23, 29, 18, 13, 19, 27, 31, 39, 33, 37, 23, 29, 32, 44, 26, 22,
    51, 39, 25, 53, 46, 28, 20, 32, 38, 51, 66, 28, 29, 43, 33, 34, 31, 34, 34, 24, 46, 21, 43, 29,
    54, 18, 25, 27, 44, 27, 33, 20, 29, 37, 36, 20, 22, 25, 29, 39, 20, 41, 37, 37, 21, 26, 20, 37,
    20, 30, 54, 55, 24, 43, 41, 66, 40, 40, 44, 14, 47, 41, 14, 17, 29, 43, 27, 17, 19, 8, 30, 19,
    32, 31, 31, 32, 34, 21, 30, 18, 17, 17, 22, 14, 42, 22, 18, 31, 19, 23, 16, 23, 14, 19, 14, 19,
    34, 11, 37, 20, 12, 21, 27, 28, 23, 9, 27, 36, 27, 21, 33, 25, 33, 27, 23, 11, 70, 13, 24, 17,
    22, 28, 36, 15, 44, 11, 20, 38, 17, 19, 19, 73, 18, 37, 40, 36, 47, 31, 22, 23, 15, 17, 14, 14,
    10, 17, 32, 3, 22, 13, 26, 21, 27, 30, 21, 22, 35, 22, 20, 25, 28, 22, 35, 22, 16, 21, 29, 29,
    34, 30, 17, 25, 6, 14, 23, 28, 25, 31, 40, 22, 33, 37, 16, 33, 24, 41, 30, 32, 26, 17, 6, 12,
    9, 9, 13, 11, 18, 10, 21, 18, 7, 9, 6, 7, 5, 11, 15, 51, 15, 10, 14, 32, 6, 10, 22, 12,
    14, 9, 11, 13, 25, 11, 22, 23, 28, 13, 40, 23, 14, 18, 14, 12, 5, 27, 18, 12, 10, 15, 21, 23,
    21, 11, 7, 9, 24, 14, 12, 12, 18, 14, 9, 13, 12, 11, 14, 20, 8, 36, 37, 6, 24, 20, 28, 23,
    11, 13, 21, 72, 13, 20, 17, 8, 19, 13, 14, 17, 7, 19, 53, 17, 16, 16, 5, 23, 11, 13, 12, 9,
    9, 5, 8, 29, 22, 35, 45, 48, 43, 14, 31, 7, 10, 10, 9, 8, 18, 19, 2, 29, 176, 7, 8, 9,
    4, 8, 5, 6, 5, 6, 8, 8, 3, 18, 3, 3, 21, 26, 9, 8, 24, 14, 10, 8, 12, 15, 21, 10,
    20, 14, 9, 6, 33, 22, 35, 27, 23, 35, 27, 36, 18, 32, 31, 28, 25, 35, 33, 33, 28, 24, 29, 30,
    31, 29, 35, 34, 28, 28, 27, 28, 27, 33, 31, 18, 26, 22, 17, 19, 12, 29, 17, 18, 20, 10, 14, 17,
    17, 11, 16, 16, 12, 14, 14, 31, 22, 26, 6, 30, 13, 25, 23, 20, 34, 16, 6, 22, 32, 9, 14, 14,
    7, 25, 6, 17, 25, 18, 23, 12, 21, 13, 29, 24, 33, 9, 20, 24, 17, 10, 22, 38, 22, 8, 31, 29,
    25, 28, 28, 25, 13, 15, 22, 26, 11, 23, 15, 12, 17, 13, 12, 21, 14, 21, 22, 11, 12, 19, 11, 25,
    24, 19, 37, 25, 31, 31, 30, 34, 23, 25, 25, 23, 17, 27, 22, 21, 21, 27, 23, 15, 18, 14, 30, 40,
    10, 38, 24, 22, 17, 32, 24, 40, 44, 26, 22, 19, 32, 21, 28, 18, 16, 18, 22, 13, 30, 5, 28, 7,
    47, 39, 46, 64, 34, 22, 22, 66, 22, 22, 28, 10, 27, 17, 17, 14, 27, 18, 11, 22, 25, 28, 23, 23,
    8, 63, 24, 32, 14, 44, 37, 31, 49, 27, 17, 21, 36, 26, 21, 26, 18, 32, 33, 31, 15, 38, 28, 23,
    29, 49, 26, 20, 27, 31, 25, 24, 23, 35, 21, 49, 33, 34, 30, 29, 28, 27, 27, 21, 45, 13, 9, 25,
    5, 19, 15, 11, 16, 14, 17, 15, 11, 15, 15, 10, 20, 27, 5, 21, 15, 16, 15, 13, 27, 14, 17, 14,
    15, 21, 16, 11, 10, 11, 16, 13, 12, 14, 14, 16, 20, 14, 14, 19, 17, 20, 19, 18, 15, 20, 15, 23,
    17, 17, 10, 14, 11, 15, 14, 23, 17, 12, 17, 14, 9, 21, 14, 17, 24, 11, 18, 12, 14, 26, 20, 24,
    28, 15, 21, 17, 21, 31, 16, 16, 31, 16, 25, 19, 20, 24, 27, 30, 21, 19, 21, 26, 27, 19, 31, 19,
    29, 21, 25, 21, 25, 23, 25, 22, 29, 23, 20, 23, 12, 13, 20, 22, 22, 17, 38, 23, 34, 36, 18, 37,
    40, 22, 25, 34, 35, 19, 32, 27, 21, 30, 31, 33, 27, 33, 31, 33, 37, 47, 34, 28, 33, 30, 35, 27,
    40, 28, 32, 31, 26, 28, 34, 39, 41, 32, 29, 26, 37, 26, 32, 23, 31, 28, 20, 31, 38, 22, 35, 38,
    37, 9, 73, 68, 70, 60, 61, 68, 63, 50, 32, 73, 89, 74, 54, 54, 49, 41, 24, 36, 33, 40, 50, 27,
    31, 42, 36, 29, 38, 38, 46, 26, 46, 40, 4, 8, 12, 12, 16, 9, 8, 64, 41, 66, 16, 25, 23, 17,
    25, 48, 34, 29, 34, 38, 42, 30, 50, 58, 36, 39, 28, 27, 35, 30, 34, 46, 46, 39, 51, 46, 75, 66,
    20, 45, 28, 35, 41, 43, 56, 37, 38, 50, 52, 33, 44, 37, 72, 47, 20, 80, 52, 38, 44, 39, 49, 50,
    56, 62, 42, 54, 59, 35, 35, 32, 31, 37, 43, 48, 47, 38, 71, 56, 53, 51, 25, 36, 54, 47, 71, 53,
    59, 41, 42, 57, 50, 38, 31, 27, 33, 26, 40, 42, 31, 25, 26, 47, 26, 37, 42, 15, 60, 40, 43, 48,
    30, 25, 52, 28, 41, 40, 34, 28, 40, 38, 40, 30, 35, 27, 27, 32, 44, 31, 32, 29, 31, 25, 21, 23,
    25, 39, 33, 21, 36, 21, 14, 23, 33, 27, 31, 16, 23, 21, 13, 20, 40, 13, 27, 33, 34, 31, 13, 40,
    58, 24, 24, 17, 18, 18, 21, 18, 16, 24, 15, 18, 33, 21, 13, 24, 21, 29, 31, 26, 18, 23, 22, 21,
    32, 33, 24, 30, 30, 21, 23, 29, 23, 25, 18, 10, 20, 13, 18, 28, 12, 17, 18, 20, 15, 16, 16, 25,
    21, 18, 26, 17, 22, 16, 15, 15, 25, 25, 25, 22, 19, 14, 21, 22, 18, 10, 29, 24, 21, 21, 13, 15,
    14, 18, 19, 16, 14, 20, 28, 13, 28, 39, 40, 29, 25, 27, 26, 18, 17, 20, 25, 20, 29, 22, 11, 14,
    17, 17, 13, 21, 11, 19, 18, 18, 20, 8, 21, 18, 24, 21, 15, 27, 21,
];

static VM_GERMAN: &[u8] = &[
    31, 25, 24, 26, 32, 22, 24, 22, 29, 32, 32, 20, 18, 24, 21, 16, 27, 33, 38, 18, 34, 24, 20, 67,
    34, 35, 46, 22, 35, 43, 54, 33, 20, 31, 29, 43, 36, 30, 23, 23, 57, 38, 34, 34, 28, 34, 31, 22,
    33, 26, 22, 25, 22, 31, 23, 30, 29, 28, 35, 29, 10, 51, 22, 31, 27, 36, 16, 27, 25, 26, 37, 30,
    33, 18, 40, 37, 21, 43, 46, 38, 18, 35, 23, 35, 35, 38, 29, 31, 43, 38, 17, 16, 17, 35, 26, 23,
    38, 36, 24, 20, 47, 8, 59, 57, 33, 34, 16, 30, 37, 27, 24, 33, 44, 23, 55, 46, 34, 54, 34, 51,
    49, 31, 27, 89, 26, 23, 36, 35, 16, 33, 45, 41, 35, 28, 32, 22, 29, 35, 41, 30, 25, 19, 65, 23,
    31, 39, 17, 54, 42, 56, 29, 34, 13, 46, 37, 29, 49, 33, 25, 26, 20, 29, 22, 32, 31, 19, 29, 23,
    22, 20, 22, 21, 20, 23, 29, 26, 22, 19, 19, 26, 69, 28, 20, 30, 52, 29, 12, 18, 24, 17, 24, 15,
    27, 26, 35, 27, 43, 23, 24, 33, 15, 63, 10, 18, 28, 51, 9, 45, 34, 16, 33, 36, 23, 31, 24, 31,
    40, 25, 35, 57, 18, 40, 15, 25, 20, 20, 31, 13, 31, 30, 48, 25, 22, 23, 18, 22, 28, 36, 21, 22,
    12, 21, 17, 22, 27, 27, 15, 25, 23, 52, 35, 23, 58, 30, 24, 42, 16, 23, 28, 23, 44, 25, 12, 25,
    11, 31, 13, 27, 32, 39, 12, 25, 23, 29, 18, 13, 19, 27, 31, 39, 33, 37, 23, 29, 32, 44, 26, 22,
    51, 39, 25, 53, 46, 28, 20, 32, 38, 51, 66, 28, 29, 43, 33, 34, 31, 34, 34, 24, 46, 21, 43, 29,
    54, 18, 25, 27, 44, 27, 33, 20, 29, 37, 36, 20, 22, 25, 29, 39, 20, 41, 37, 37, 21, 26, 20, 37,
    20, 30, 54, 55, 24, 43, 41, 66, 40, 40, 44, 14, 47, 41, 14, 17, 29, 43, 27, 17, 19, 8, 30, 19,
    32, 31, 31, 32, 34, 21, 30, 18, 17, 17, 22, 14, 42, 22, 18, 31, 19, 23, 16, 23, 14, 19, 14, 19,
    34, 11, 37, 20, 12, 21, 27, 28, 23, 9, 27, 36, 27, 21, 33, 25, 33, 27, 23, 11, 70, 13, 24, 17,
    22, 28, 36, 15, 44, 11, 20, 38, 17, 19, 19, 73, 18, 37, 40, 36, 47, 31, 22, 23, 15, 17, 14, 14,
    10, 17, 32, 3, 22, 13, 26, 21, 27, 30, 21, 22, 35, 22, 20, 25, 28, 22, 35, 22, 16, 21, 29, 29,
    34, 30, 17, 25, 6, 14, 23, 28, 25, 31, 40, 22, 33, 37, 16, 33, 24, 41, 30, 32, 26, 17, 6, 12,
    9, 9, 13, 11, 18, 10, 21, 18, 7, 9, 6, 7, 5, 11, 15, 51, 15, 10, 14, 32, 6, 10, 22, 12,
    14, 9, 11, 13, 25, 11, 22, 23, 28, 13, 40, 23, 14, 18, 14, 12, 5, 27, 18, 12, 10, 15, 21, 23,
    21, 11, 7, 9, 24, 14, 12, 12, 18, 14, 9, 13, 12, 11, 14, 20, 8, 36, 37, 6, 24, 20, 28, 23,
    11, 13, 21, 72, 13, 20, 17, 8, 19, 13, 14, 17, 7, 19, 53, 17, 16, 16, 5, 23, 11, 13, 12, 9,
    9, 5, 8, 29, 22, 35, 45, 48, 43, 14, 31, 7, 10, 10, 9, 8, 18, 19, 2, 29, 176, 7, 8, 9,
    4, 8, 5, 6, 5, 6, 8, 8, 3, 18, 3, 3, 21, 26, 9, 8, 24, 14, 10, 8, 12, 15, 21, 10,
    20, 14, 9, 6, 33, 22, 35, 27, 23, 35, 27, 36, 18, 32, 31, 28, 25, 35, 33, 33, 28, 24, 29, 30,
    31, 29, 35, 34, 28, 28, 27, 28, 27, 33, 31, 18, 26, 22, 17, 19, 12, 29, 17, 18, 20, 10, 14, 17,
    17, 11, 16, 16, 12, 14, 14, 31, 22, 26, 6, 30, 13, 25, 23, 20, 34, 16, 6, 22, 32, 9, 14, 14,
    7, 25, 6, 17, 25, 18, 23, 12, 21, 13, 29, 24, 33, 9, 20, 24, 17, 10, 22, 38, 22, 8, 31, 29,
    25, 28, 28, 25, 13, 15, 22, 26, 11, 23, 15, 12, 17, 13, 12, 21, 14, 21, 22, 11, 12, 19, 11, 25,
    24, 19, 37, 25, 31, 31, 30, 34, 23, 25, 25, 23, 17, 27, 22, 21, 21, 27, 23, 15, 18, 14, 30, 40,
    10, 38, 24, 22, 17, 32, 24, 40, 44, 26, 22, 19, 32, 21, 28, 18, 16, 18, 22, 13, 30, 5, 28, 7,
    47, 39, 46, 64, 34, 22, 22, 66, 22, 22, 28, 10, 27, 17, 17, 14, 27, 18, 11, 22, 25, 28, 23, 23,
    8, 63, 24, 32, 14, 44, 37, 31, 49, 27, 17, 21, 36, 26, 21, 26, 18, 32, 33, 31, 15, 38, 28, 23,
    29, 49, 26, 20, 27, 31, 25, 24, 23, 35, 21, 49, 33, 34, 30, 29, 28, 27, 27, 21, 45, 13, 9, 25,
    5, 19, 15, 11, 16, 14, 17, 15, 11, 15, 15, 10, 20, 27, 5, 21, 15, 16, 15, 13, 27, 14, 17, 14,
    15, 21, 16, 11, 10, 11, 16, 13, 12, 14, 14, 16, 20, 14, 14, 19, 17, 20, 19, 18, 15, 20, 15, 23,
    17, 17, 10, 14, 11, 15, 14, 23, 17, 12, 17, 14, 9, 21, 14, 17, 24, 25, 23, 17, 25, 48, 34, 29,
    34, 38, 42, 30, 50, 58, 36, 39, 28, 27, 35, 30, 34, 46, 46, 39, 51, 46, 75, 66, 20, 45, 28, 35,
    41, 43, 56, 37, 38, 50, 52, 33, 44, 37, 72, 47, 20, 80, 52, 38, 44, 39, 49, 50, 56, 62, 42, 54,
    59, 35, 35, 32, 31, 37, 43, 48, 47, 38, 71, 56, 53, 51, 25, 36, 54, 47, 71, 53, 59, 41, 42, 57,
    50, 38, 31, 27, 33, 26, 40, 42, 31, 25, 26, 47, 26, 37, 42, 15, 60, 40, 43, 48, 30, 25, 52, 28,
    41, 40, 34, 28, 40, 38, 40, 30, 35, 27, 27, 32, 44, 31, 32, 29, 31, 25, 21, 23, 25, 39, 33, 21,
    36, 21, 14, 23, 33, 27, 31, 16, 23, 21, 13, 20, 40, 13, 27, 33, 34, 31, 13, 40, 58, 24, 24, 17,
    18, 18, 21, 18, 16, 24, 15, 18, 33, 21, 13, 24, 21, 29, 31, 26, 18, 23, 22, 21, 32, 33, 24, 30,
    30, 21, 23, 29, 23, 25, 18, 10, 20, 13, 18, 28, 12, 17, 18, 20, 15, 16, 16, 25, 21, 18, 26, 17,
    22, 16, 15, 15, 25, 14, 18, 19, 16, 14, 20, 28, 13, 28, 39, 40, 29, 25, 27, 26, 18, 17, 20, 25,
    25, 22, 19, 14, 21, 22, 18, 10, 29, 24, 21, 21, 13, 15, 25, 20, 29, 22, 11, 14, 17, 17, 13, 21,
    11, 19, 18, 18, 20, 8, 21, 18, 24, 21, 15, 27, 21,
];

static VM_LENINGRAD: &[u8] = &[
    31, 25, 24, 26, 32, 22, 24, 22, 29, 32, 32, 20, 18, 24, 21, 16, 27, 33, 38, 18, 34, 24, 20, 67,
    34, 35, 46, 22, 35, 43, 54, 33, 20, 31, 29, 43, 36, 30, 23, 23, 57, 38, 34, 34, 28, 34, 31, 22,
    33, 26, 22, 25, 22, 31, 23, 30, 29, 28, 35, 29, 10, 51, 22, 31, 27, 36, 16, 27, 25, 26, 37, 30,
    33, 18, 40, 37, 21, 43, 46, 38, 18, 35, 23, 35, 35, 38, 29, 31, 43, 38, 17, 16, 17, 35, 26, 23,
    38, 36, 24, 20, 47, 8, 59, 57, 33, 34, 16, 30, 37, 27, 24, 33, 44, 23, 55, 46, 34, 54, 34, 51,
    49, 31, 27, 89, 26, 23, 36, 35, 16, 33, 45, 41, 35, 28, 32, 22, 29, 35, 41, 30, 25, 19, 65, 23,
    31, 39, 17, 54, 42, 56, 29, 34, 13, 46, 37, 29, 49, 33, 25, 26, 20, 29, 22, 32, 31, 19, 29, 23,
    22, 20, 22, 21, 20, 23, 29, 26, 22, 19, 19, 26, 69, 28, 20, 30, 52, 29, 12, 18, 24, 17, 24, 15,
    27, 26, 35, 27, 43, 23, 24, 33, 15, 63, 10, 18, 28, 51, 9, 45, 34, 16, 33, 36, 23, 31, 24, 31,
    40, 25, 35, 57, 18, 40, 15, 25, 20, 20, 31, 13, 31, 30, 48, 25, 28, 36, 21, 22, 12, 21, 17, 22,
    27, 27, 15, 25, 23, 52, 35, 23, 58, 30, 24, 42, 16, 23, 28, 23, 44, 25, 12, 25, 11, 31, 13, 27,
    32, 39, 12, 25, 23, 29, 18, 13, 19, 27, 31, 39, 33, 37, 23, 29, 32, 44, 26, 22, 51, 39, 25, 53,
    46, 28, 20, 32, 38, 51, 66, 28, 29, 43, 33, 34, 31, 34, 34, 24, 46, 21, 43, 29, 54, 18, 25, 27,
    44, 27, 33, 20, 29, 37, 36, 20, 22, 25, 29, 38, 20, 41, 37, 37, 21, 26, 20, 37, 20, 30, 31, 22,
    26, 6, 30, 13, 25, 23, 20, 34, 16, 6, 22, 32, 9, 14, 14, 7, 25, 6, 17, 25, 18, 23, 12, 21,
    13, 29, 24, 33, 9, 20, 24, 17, 10, 22, 38, 22, 8, 31, 29, 25, 28, 28, 25, 13, 15, 22, 26, 11,
    23, 15, 12, 17, 13, 12, 21, 14, 21, 22, 11, 12, 19, 11, 25, 24, 19, 37, 25, 31, 31, 30, 34, 23,
    25, 25, 23, 17, 27, 22, 21, 21, 27, 23, 15, 18, 14, 30, 40, 10, 38, 24, 22, 17, 32, 24, 40, 44,
    26, 22, 19, 32, 21, 28, 18, 16, 18, 22, 13, 30, 5, 28, 7, 47, 39, 46, 64, 34, 28, 10, 27, 17,
    17, 14, 27, 18, 11, 22, 25, 28, 23, 23, 8, 63, 24, 32, 14, 44, 37, 31, 49, 27, 17, 21, 36, 26,
    21, 26, 18, 32, 33, 31, 15, 38, 28, 23, 29, 49, 26, 20, 27, 31, 25, 24, 23, 35, 9, 25, 5, 19,
    15, 11, 16, 14, 17, 15, 11, 15, 15, 10, 20, 27, 5, 21, 15, 16, 15, 13, 27, 14, 17, 14, 15, 21,
    16, 11, 10, 11, 16, 13, 12, 14, 14, 16, 20, 14, 14, 19, 17, 20, 19, 18, 15, 20, 15, 23, 17, 17,
    10, 14, 11, 15, 14, 23, 17, 12, 17, 14, 9, 21, 14, 17, 24, 54, 55, 24, 43, 41, 66, 40, 40, 44,
    14, 47, 41, 14, 17, 29, 43, 27, 17, 19, 8, 30, 19, 32, 31, 31, 32, 34, 21, 30, 18, 17, 17, 22,
    14, 42, 22, 18, 31, 19, 23, 16, 23, 14, 19, 14, 19, 34, 11, 37, 20, 12, 21, 27, 28, 23, 9, 27,
    36, 27, 21, 33, 25, 33, 27, 23, 6, 12, 9, 9, 13, 11, 18, 10, 21, 18, 7, 9, 6, 7, 5, 11,
    15, 51, 15, 10, 14, 32, 6, 10, 22, 12, 14, 9, 11, 13, 25, 11, 22, 23, 28, 13, 40, 23, 14, 18,
    14, 12, 5, 27, 18, 12, 10, 15, 21, 23, 21, 11, 7, 9, 24, 14, 12, 12, 18, 14, 9, 13, 12, 11,
    14, 20, 8, 36, 37, 6, 24, 20, 28, 23, 11, 13, 21, 72, 13, 20, 17, 8, 19, 13, 14, 17, 7, 19,
    53, 17, 16, 16, 5, 23, 11, 13, 12, 9, 9, 5, 8, 29, 22, 35, 45, 48, 43, 14, 31, 7, 10, 10,
    9, 8, 18, 19, 2, 29, 176, 7, 8, 9, 4, 8, 5, 6, 5, 6, 8, 8, 3, 18, 3, 3, 21, 26,
    9, 8, 24, 14, 10, 8, 12, 15, 21, 10, 20, 14, 9, 6, 22, 13, 26, 21, 27, 30, 21, 22, 35, 22,
    20, 25, 28, 22, 35, 22, 16, 21, 29, 29, 34, 30, 17, 25, 6, 14, 23, 28, 25, 31, 40, 22, 33, 37,
    16, 33, 24, 41, 30, 32, 26, 17, 33, 22, 35, 27, 23, 35, 27, 36, 18, 32, 31, 28, 25, 35, 33, 33,
    28, 24, 29, 30, 31, 29, 35, 34, 28, 28, 27, 28, 27, 33, 31, 22, 23, 18, 22, 17, 17, 11, 16, 16,
    12, 14, 14, 18, 26, 22, 17, 19, 12, 29, 17, 18, 20, 10, 14, 22, 22, 66, 22, 22, 22, 23, 15, 17,
    14, 14, 10, 17, 32, 3, 21, 49, 33, 34, 30, 29, 28, 27, 27, 21, 45, 13, 11, 70, 13, 24, 17, 22,
    28, 36, 15, 44, 11, 20, 38, 17, 19, 19, 72, 18, 37, 40, 36, 47, 31,
];

static VM_MT: &[u8] = &[
    31, 25, 24, 26, 32, 22, 24, 22, 29, 32, 32, 20, 18, 24, 21, 16, 27, 33, 38, 18, 34, 24, 20, 67,
    34, 35, 46, 22, 35, 43, 54, 33, 20, 31, 29, 43, 36, 30, 23, 23, 57, 38, 34, 34, 28, 34, 31, 22,
    33, 26, 22, 25, 22, 31, 23, 30, 29, 28, 35, 29, 10, 51, 22, 31, 27, 36, 16, 27, 25, 26, 37, 30,
    33, 18, 40, 37, 21, 43, 46, 38, 18, 35, 23, 35, 35, 38, 29, 31, 43, 38, 17, 16, 17, 35, 26, 23,
    38, 36, 24, 20, 47, 8, 59, 57, 33, 34, 16, 30, 37, 27, 24, 33, 44, 23, 55, 46, 34, 54, 34, 51,
    49, 31, 27, 89, 26, 23, 36, 35, 16, 33, 45, 41, 35, 28, 32, 22, 29, 35, 41, 30, 25, 19, 65, 23,
    31, 39, 17, 54, 42, 56, 29, 34, 13, 46, 37, 29, 49, 33, 25, 26, 20, 29, 22, 32, 31, 19, 29, 23,
    22, 20, 22, 21, 20, 23, 29, 26, 22, 19, 19, 26, 69, 28, 20, 30, 52, 29, 12, 18, 24, 17, 24, 15,
    27, 26, 35, 27, 43, 23, 24, 33, 15, 63, 10, 18, 28, 51, 9, 45, 34, 16, 33, 36, 23, 31, 24, 31,
    40, 25, 35, 57, 18, 40, 15, 25, 20, 20, 31, 13, 31, 30, 48, 25, 28, 36, 21, 22, 12, 21, 17, 22,
    27, 27, 15, 25, 23, 52, 35, 23, 58, 30, 24, 42, 16, 23, 28, 23, 44, 25, 12, 25, 11, 31, 13, 27,
    32, 39, 12, 25, 23, 29, 18, 13, 19, 27, 31, 39, 33, 37, 23, 29, 32, 44, 26, 22, 51, 39, 25, 53,
    46, 28, 20, 32, 38, 51, 66, 28, 29, 43, 33, 34, 31, 34, 34, 24, 46, 21, 43, 29, 54, 18, 25, 27,
    44, 27, 33, 20, 29, 37, 36, 20, 22, 25, 29, 38, 20, 41, 37, 37, 21, 26, 20, 37, 20, 30, 31, 22,
    26, 6, 30, 13, 25, 23, 20, 34, 16, 6, 22, 32, 9, 14, 14, 7, 25, 6, 17, 25, 18, 23, 12, 21,
    13, 29, 24, 33, 9, 20, 24, 17, 10, 22, 38, 22, 8, 31, 29, 25, 28, 28, 25, 13, 15, 22, 26, 11,
    23, 15, 12, 17, 13, 12, 21, 14, 21, 22, 11, 12, 19, 11, 25, 24, 19, 37, 25, 31, 31, 30, 34, 23,
    25, 25, 23, 17, 27, 22, 21, 21, 27, 23, 15, 18, 14, 30, 40, 10, 38, 24, 22, 17, 32, 24, 40, 44,
    26, 22, 19, 32, 21, 28, 18, 16, 18, 22, 13, 30, 5, 28, 7, 47, 39, 46, 64, 34, 28, 10, 27, 17,
    17, 14, 27, 18, 11, 22, 25, 28, 23, 23, 8, 63, 24, 32, 14, 44, 37, 31, 49, 27, 17, 21, 36, 26,
    21, 26, 18, 32, 33, 31, 15, 38, 28, 23, 29, 49, 26, 20, 27, 31, 25, 24, 23, 35, 9, 25, 5, 19,
    15, 11, 16, 14, 17, 15, 11, 15, 15, 10, 20, 27, 5, 21, 15, 16, 15, 13, 27, 14, 17, 14, 15, 21,
    16, 11, 10, 11, 16, 13, 12, 14, 14, 16, 20, 14, 14, 19, 17, 20, 19, 18, 15, 20, 15, 23, 17, 17,
    10, 14, 11, 15, 14, 23, 17, 12, 17, 14, 9, 21, 14, 17, 24, 6, 12, 9, 9, 13, 11, 18, 10, 21,
    18, 7, 9, 6, 7, 5, 11, 15, 51, 15, 10, 14, 32, 6, 10, 22, 12, 14, 9, 11, 13, 25, 11, 22,
    23, 28, 13, 40, 23, 14, 18, 14, 12, 5, 27, 18, 12, 10, 15, 21, 23, 21, 11, 7, 9, 24, 14, 12,
    12, 18, 14, 9, 13, 12, 11, 14, 20, 8, 36, 37, 6, 24, 20, 28, 23, 11, 13, 21, 72, 13, 20, 17,
    8, 19, 13, 14, 17, 7, 19, 53, 17, 16, 16, 5, 23, 11, 13, 12, 9, 9, 5, 8, 29, 22, 35, 45,
    48, 43, 14, 31, 7, 10, 10, 9, 8, 18, 19, 2, 29, 176, 7, 8, 9, 4, 8, 5, 6, 5, 6, 8,
    8, 3, 18, 3, 3, 21, 26, 9, 8, 24, 14, 10, 8, 12, 15, 21, 10, 20, 14, 9, 6, 22, 13, 26,
    21, 27, 30, 21, 22, 35, 22, 20, 25, 28, 22, 35, 22, 16, 21, 29, 29, 34, 30, 17, 25, 6, 14, 23,
    28, 25, 31, 40, 22, 33, 37, 16, 33, 24, 41, 30, 32, 26, 17, 33, 22, 35, 27, 23, 35, 27, 36, 18,
    32, 31, 28, 25, 35, 33, 33, 28, 24, 29, 30, 31, 29, 35, 34, 28, 28, 27, 28, 27, 33, 31, 22, 23,
    18, 22, 17, 17, 11, 16, 16, 12, 14, 14, 18, 26, 22, 17, 19, 12, 29, 17, 18, 20, 10, 14, 22, 22,
    66, 22, 22, 22, 23, 15, 17, 14, 14, 10, 17, 32, 3, 21, 49, 33, 34, 30, 29, 28, 27, 27, 21, 45,
    13, 11, 70, 13, 24, 17, 22, 28, 36, 15, 44, 11, 20, 38, 17, 19, 19, 72, 18, 37, 40, 36, 47, 31,
    54, 55, 24, 43, 41, 66, 40, 40, 44, 14, 47, 41, 14, 17, 29, 43, 27, 17, 19, 8, 30, 19, 32, 31,
    31, 32, 34, 21, 30, 18, 17, 17, 22, 14, 42, 22, 18, 31, 19, 23, 16, 23, 14, 19, 14, 19, 34, 11,
    37, 20, 12, 21, 27, 28, 23, 9, 27, 36, 27, 21, 33, 25, 33, 27, 23,
];

static VM_CALVIN: &[u8] = &[
    31, 25, 24, 26, 32, 22, 24, 22, 29, 32, 32, 20, 18, 24, 21, 16, 27, 33, 38, 18, 34, 24, 20, 67,
    34, 35, 46, 22, 35, 43, 55, 32, 20, 31, 29, 43, 36, 30, 23, 23, 57, 38, 34, 34, 28, 34, 31, 22,
    33, 26, 22, 25, 22, 31, 23, 30, 25, 32, 35, 29, 10, 51, 22, 31, 27, 36, 16, 27, 25, 26, 36, 31,
    33, 18, 40, 37, 21, 43, 46, 38, 18, 35, 23, 35, 35, 38, 29, 31, 43, 38, 17, 16, 17, 35, 19, 30,
    38, 36, 24, 20, 47, 8, 59, 57, 33, 34, 16, 30, 37, 27, 24, 33, 44, 23, 55, 46, 34, 54, 34, 51,
    49, 31, 27, 89, 26, 23, 36, 35, 15, 34, 45, 41, 50, 13, 32, 22, 29, 35, 41, 30, 25, 18, 65, 23,
    31, 39, 17, 54, 42, 56, 29, 34, 13, 46, 37, 29, 49, 33, 25, 26, 20, 29, 22, 32, 32, 18, 29, 23,
    22, 20, 22, 21, 20, 23, 30, 25, 22, 19, 19, 26, 68, 29, 20, 30, 52, 29, 12, 18, 24, 17, 24, 15,
    27, 26, 35, 27, 43, 23, 24, 33, 15, 63, 10, 18, 28, 51, 9, 45, 34, 16, 33, 36, 23, 31, 24, 31,
    40, 25, 35, 57, 18, 40, 15, 25, 20, 20, 31, 13, 31, 30, 48, 25, 22, 23, 18, 22, 28, 36, 21, 22,
    12, 21, 17, 22, 27, 27, 15, 25, 23, 52, 35, 23, 58, 30, 24, 43, 15, 23, 28, 23, 44, 25, 12, 25,
    11, 31, 13, 27, 32, 39, 12, 25, 23, 29, 18, 13, 19, 27, 31, 39, 33, 37, 23, 29, 33, 43, 26, 22,
    51, 39, 25, 53, 46, 28, 34, 18, 38, 51, 66, 28, 29, 43, 33, 34, 31, 34, 34, 24, 46, 21, 43, 29,
    54, 18, 25, 27, 44, 27, 33, 20, 29, 37, 36, 21, 21, 25, 29, 38, 20, 41, 37, 37, 21, 26, 20, 37,
    20, 30, 54, 55, 24, 43, 26, 81, 40, 40, 44, 14, 47, 40, 14, 17, 29, 43, 27, 17, 19, 8, 30, 19,
    32, 31, 31, 32, 34, 21, 30, 17, 18, 17, 22, 14, 42, 22, 18, 31, 19, 23, 16, 22, 15, 19, 14, 19,
    34, 11, 37, 20, 12, 21, 27, 28, 23, 9, 27, 36, 27, 21, 33, 25, 33, 27, 23, 11, 70, 13, 24, 17,
    22, 28, 36, 15, 44, 11, 20, 32, 23, 19, 19, 73, 18, 38, 39, 36, 47, 31, 22, 23, 15, 17, 14, 14,
    10, 17, 32, 3, 22, 13, 26, 21, 27, 30, 21, 22, 35, 22, 20, 25, 28, 22, 35, 22, 16, 21, 29, 29,
    34, 30, 17, 25, 6, 14, 23, 28, 25, 31, 40, 22, 33, 37, 16, 33, 24, 38, 38, 28, 25, 17, 6, 12,
    9, 9, 13, 11, 18, 10, 21, 18, 7, 9, 6, 7, 5, 11, 15, 51, 15, 10, 14, 32, 6, 10, 22, 12,
    14, 9, 11, 13, 25, 11, 22, 23, 28, 13, 40, 23, 14, 18, 14, 12, 5, 27, 18, 12, 10, 15, 21, 23,
    21, 11, 7, 9, 24, 14, 12, 12, 18, 14, 9, 13, 12, 11, 14, 20, 8, 36, 37, 6, 24, 20, 28, 23,
    11, 13, 21, 72, 13, 20, 17, 8, 19, 13, 14, 17, 7, 19, 53, 17, 16, 16, 5, 23, 11, 13, 12, 9,
    9, 5, 8, 29, 22, 35, 45, 48, 43, 14, 31, 7, 10, 10, 9, 8, 18, 19, 2, 29, 176, 7, 8, 9,
    4, 8, 5, 6, 5, 6, 8, 8, 3, 18, 3, 3, 21, 26, 9, 8, 24, 14, 10, 8, 12, 15, 21, 10,
    20, 14, 9, 6, 33, 22, 35, 27, 23, 35, 27, 36, 18, 32, 31, 28, 25, 35, 33, 33, 28, 24, 29, 30,
    31, 29, 35, 34, 28, 28, 27, 28, 27, 33, 31, 18, 26, 22, 16, 20, 12, 29, 17, 18, 20, 8, 16, 17,
    17, 11, 16, 16, 13, 13, 14, 31, 22, 26, 6, 30, 13, 25, 23, 20, 34, 16, 6, 22, 32, 9, 14, 14,
    7, 25, 6, 17, 25, 18, 23, 12, 21, 13, 29, 24, 33, 9, 20, 24, 17, 10, 22, 38, 22, 8, 31, 29,
    25, 28, 28, 25, 13, 15, 22, 26, 11, 23, 15, 12, 17, 13, 12, 21, 14, 21, 22, 11, 12, 19, 12, 25,
    24, 19, 37, 25, 31, 31, 30, 34, 22, 26, 25, 23, 17, 27, 22, 21, 21, 27, 23, 15, 18, 14, 30, 40,
    10, 38, 24, 22, 17, 32, 24, 40, 44, 26, 22, 19, 32, 21, 28, 18, 16, 18, 22, 13, 30, 5, 28, 7,
    47, 39, 46, 64, 34, 22, 22, 66, 22, 22, 28, 10, 27, 17, 17, 14, 27, 18, 11, 22, 25, 28, 23, 23,
    8, 63, 24, 32, 14, 44, 37, 31, 49, 27, 17, 21, 36, 26, 21, 26, 18, 32, 33, 31, 15, 38, 28, 23,
    29, 49, 26, 20, 27, 31, 25, 24, 23, 35, 21, 49, 30, 37, 31, 28, 28, 27, 27, 21, 45, 13, 11, 23,
    5, 19, 15, 11, 16, 14, 17, 15, 11, 15, 16, 9, 20, 32, 21, 15, 16, 15, 13, 27, 14, 17, 14, 15,
    21, 16, 11, 10, 11, 16, 13, 12, 13, 15, 16, 20, 15, 13, 19, 17, 20, 19, 18, 15, 20, 15, 23, 21,
    13, 10, 14, 11, 15, 14, 23, 17, 12, 17, 14, 9, 21, 14, 17, 18, 6, 25, 23, 17, 25, 48, 34, 29,
    34, 38, 42, 30, 50, 58, 36, 39, 28, 27, 35, 30, 34, 46, 46, 39, 51, 46, 75, 66, 20, 45, 28, 35,
    41, 43, 56, 37, 38, 51, 53, 33, 44, 37, 72, 47, 20, 80, 52, 38, 44, 39, 49, 50, 56, 62, 42, 54,
    59, 35, 35, 32, 31, 37, 43, 48, 47, 38, 71, 56, 53, 51, 25, 36, 54, 47, 71, 53, 59, 41, 42, 57,
    50, 38, 31, 27, 33, 26, 40, 42, 31, 25, 26, 47, 26, 37, 42, 15, 60, 40, 43, 48, 30, 25, 52, 28,
    41, 40, 34, 28, 40, 38, 40, 30, 35, 28, 27, 32, 44, 31, 32, 29, 30, 25, 21, 23, 25, 38, 33, 21,
    36, 21, 14, 23, 33, 27, 31, 16, 22, 21, 13, 20, 40, 13, 27, 33, 34, 31, 13, 40, 58, 24, 24, 17,
    18, 18, 21, 18, 16, 24, 15, 18, 33, 21, 13, 24, 21, 29, 31, 26, 18, 23, 22, 21, 32, 33, 24, 30,
    30, 21, 23, 29, 23, 25, 18, 10, 20, 13, 18, 28, 12, 17, 18, 20, 15, 16, 16, 25, 21, 18, 26, 17,
    22, 16, 15, 15, 25, 14, 18, 19, 16, 14, 20, 28, 13, 28, 39, 40, 29, 25, 27, 26, 18, 17, 20, 25,
    25, 22, 19, 14, 21, 22, 18, 10, 29, 24, 21, 21, 13, 15, 25, 20, 29, 22, 11, 14, 17, 17, 13, 21,
    11, 19, 18, 18, 20, 8, 21, 18, 24, 21, 15, 27, 21,
];

static VM_DARBY_FR: &[u8] = &[
    31, 25, 24, 26, 32, 22, 24, 22, 29, 32, 32, 20, 18, 24, 21, 16, 27, 33, 38, 18, 34, 24, 20, 67,
    34, 35, 46, 22, 35, 43, 55, 32, 20, 31, 29, 43, 36, 30, 23, 23, 57, 38, 34, 34, 28, 34, 31, 22,
    33, 26, 22, 25, 22, 31, 23, 30, 25, 32, 35, 29, 10, 51, 22, 31, 27, 36, 16, 27, 25, 26, 36, 31,
    33, 18, 40, 37, 21, 43, 46, 38, 18, 35, 23, 35, 35, 38, 29, 31, 43, 38, 17, 16, 17, 35, 26, 23,
    38, 36, 24, 20, 47, 8, 59, 57, 33, 34, 16, 30, 37, 27, 24, 33, 44, 23, 55, 46, 34, 54, 34, 51,
    49, 31, 27, 89, 26, 23, 36, 35, 15, 34, 45, 41, 50, 13, 32, 22, 29, 35, 41, 30, 25, 18, 65, 23,
    31, 40, 17, 54, 42, 56, 29, 34, 13, 46, 37, 29, 49, 33, 25, 26, 20, 29, 22, 32, 32, 18, 29, 23,
    22, 20, 22, 21, 20, 23, 30, 25, 22, 19, 19, 26, 69, 29, 20, 30, 52, 29, 12, 18, 24, 17, 24, 15,
    27, 26, 35, 27, 43, 23, 24, 33, 15, 63, 10, 18, 28, 51, 9, 45, 34, 16, 33, 36, 23, 31, 24, 31,
    40, 25, 35, 57, 18, 40, 15, 25, 20, 20, 31, 13, 31, 30, 48, 25, 22, 23, 18, 22, 28, 36, 21, 22,
    12, 21, 17, 22, 27, 27, 15, 25, 23, 52, 35, 23, 58, 30, 24, 43, 15, 23, 28, 23, 44, 25, 12, 25,
    11, 31, 13, 27, 32, 39, 12, 25, 23, 29, 18, 13, 19, 27, 31, 39, 33, 37, 23, 29, 33, 43, 26, 22,
    51, 39, 25, 53, 46, 28, 34, 18, 38, 51, 66, 28, 29, 43, 33, 34, 31, 34, 34, 24, 46, 21, 43, 29,
    54, 18, 25, 27, 44, 27, 33, 20, 29, 37, 36, 21, 21, 25, 29, 38, 20, 41, 37, 37, 21, 26, 20, 37,
    20, 30, 54, 55, 24, 43, 26, 81, 40, 40, 44, 14, 47, 40, 14, 17, 29, 43, 27, 17, 19, 8, 30, 19,
    32, 31, 31, 32, 34, 21, 30, 17, 18, 17, 22, 14, 42, 22, 18, 31, 19, 23, 16, 22, 15, 19, 14, 19,
    34, 11, 37, 20, 12, 21, 27, 28, 23, 9, 27, 36, 27, 21, 33, 25, 33, 27, 23, 11, 70, 13, 24, 17,
    22, 28, 36, 15, 44, 11, 20, 32, 23, 19, 19, 73, 18, 38, 39, 36, 47, 31, 22, 23, 15, 17, 14, 14,
    10, 17, 32, 3, 22, 13, 26, 21, 27, 30, 21, 22, 35, 22, 20, 25, 28, 22, 35, 22, 16, 21, 29, 29,
    34, 30, 17, 25, 6, 14, 23, 28, 25, 31, 40, 22, 33, 37, 16, 33, 24, 38, 38, 27, 25, 17, 6, 12,
    8, 8, 12, 10, 17, 9, 20, 18, 7, 8, 5, 7, 5, 11, 15, 50, 14, 9, 13, 31, 6, 10, 22, 12,
    14, 9, 11, 12, 24, 11, 22, 22, 28, 12, 40, 22, 13, 17, 13, 11, 5, 26, 17, 11, 9, 14, 20, 23,
    19, 9, 6, 7, 23, 13, 11, 11, 17, 12, 8, 12, 11, 10, 13, 20, 7, 35, 36, 5, 24, 20, 28, 23,
    10, 12, 20, 72, 13, 19, 16, 8, 18, 12, 13, 17, 7, 18, 52, 17, 16, 15, 5, 23, 11, 13, 12, 9,
    9, 5, 8, 28, 22, 35, 45, 48, 43, 13, 31, 7, 10, 10, 9, 8, 18, 19, 2, 29, 176, 7, 8, 9,
    4, 8, 5, 6, 5, 6, 8, 8, 3, 18, 3, 3, 21, 26, 9, 8, 24, 13, 10, 7, 12, 15, 21, 10,
    20, 14, 9, 6, 33, 22, 35, 27, 23, 35, 27, 36, 18, 32, 31, 28, 25, 35, 33, 33, 28, 24, 29, 30,
    31, 29, 35, 34, 28, 28, 27, 28, 27, 33, 31, 18, 26, 22, 16, 20, 12, 29, 17, 18, 20, 10, 14, 17,
    17, 11, 16, 16, 13, 13, 14, 31, 22, 26, 6, 30, 13, 25, 22, 21, 34, 16, 6, 22, 32, 9, 14, 14,
    7, 25, 6, 17, 25, 18, 23, 12, 21, 13, 29, 24, 33, 9, 20, 24, 17, 10, 22, 38, 22, 8, 31, 29,
    25, 28, 28, 25, 13, 15, 22, 26, 11, 23, 15, 12, 17, 13, 12, 21, 14, 21, 22, 11, 12, 19, 12, 25,
    24, 19, 37, 25, 31, 31, 30, 34, 22, 26, 25, 23, 17, 27, 22, 21, 21, 27, 23, 15, 18, 14, 30, 40,
    10, 38, 24, 22, 17, 32, 24, 40, 44, 26, 22, 19, 32, 21, 28, 18, 16, 18, 22, 13, 30, 5, 28, 7,
    47, 39, 46, 64, 34, 22, 22, 66, 22, 22, 28, 10, 27, 17, 17, 14, 27, 18, 11, 22, 25, 28, 23, 23,
    8, 63, 24, 32, 14, 44, 37, 31, 49, 27, 17, 21, 36, 26, 21, 26, 18, 32, 33, 31, 15, 38, 28, 23,
    29, 49, 26, 20, 27, 31, 25, 24, 23, 35, 21, 49, 30, 37, 31, 28, 28, 27, 27, 21, 45, 13, 11, 23,
    5, 19, 15, 11, 16, 14, 17, 15, 11, 15, 16, 9, 20, 32, 21, 15, 16, 15, 13, 27, 14, 17, 14, 15,
    21, 16, 11, 10, 11, 16, 13, 12, 13, 15, 16, 20, 15, 13, 19, 17, 20, 19, 18, 15, 20, 15, 23, 21,
    13, 10, 14, 11, 15, 14, 23, 17, 12, 17, 14, 9, 21, 14, 17, 18, 6, 25, 23, 17, 25, 48, 34, 29,
    34, 38, 42, 30, 50, 58, 36, 39, 28, 27, 35, 30, 34, 46, 46, 39, 51, 46, 75, 66, 20, 45, 28, 35,
    41, 43, 56, 37, 38, 51, 52, 33, 44, 37, 72, 47, 20, 80, 52, 38, 44, 39, 49, 50, 56, 62, 42, 54,
    59, 35, 35, 32, 31, 37, 43, 48, 47, 38, 71, 56, 53, 52, 25, 36, 54, 47, 71, 53, 59, 41, 42, 57,
    50, 38, 31, 27, 33, 26, 40, 42, 31, 25, 26, 47, 26, 37, 42, 15, 60, 40, 43, 48, 30, 25, 52, 28,
    41, 40, 34, 28, 41, 38, 40, 30, 35, 27, 27, 32, 44, 31, 32, 29, 31, 25, 21, 23, 25, 39, 33, 21,
    36, 21, 14, 23, 33, 27, 31, 16, 23, 21, 13, 20, 40, 13, 27, 33, 34, 31, 13, 40, 58, 24, 24, 17,
    18, 18, 21, 18, 16, 24, 15, 18, 33, 21, 13, 24, 21, 29, 31, 26, 18, 23, 22, 21, 32, 33, 24, 30,
    30, 21, 23, 29, 23, 25, 18, 10, 20, 13, 18, 28, 12, 17, 18, 20, 15, 16, 16, 25, 21, 18, 26, 17,
    22, 16, 15, 15, 25, 14, 18, 19, 16, 14, 20, 28, 13, 28, 39, 40, 29, 25, 27, 26, 18, 17, 20, 25,
    25, 22, 19, 14, 21, 22, 18, 10, 29, 24, 21, 21, 13, 15, 25, 20, 29, 22, 11, 14, 17, 17, 13, 21,
    11, 19, 18, 18, 20, 8, 21, 18, 24, 21, 15, 27, 21,
];

static VM_SEGOND: &[u8] = &[
    31, 25, 24, 26, 32, 22, 24, 22, 29, 32, 32, 20, 18, 24, 21, 16, 27, 33, 38, 18, 34, 24, 20, 67,
    34, 35, 46, 22, 35, 43, 55, 32, 20, 31, 29, 43, 36, 30, 23, 23, 57, 38, 34, 34, 28, 34, 31, 22,
    33, 26, 22, 25, 22, 31, 23, 30, 29, 28, 35, 29, 10, 51, 22, 31, 27, 36, 16, 27, 25, 26, 36, 31,
    33, 18, 40, 37, 21, 43, 46, 38, 18, 35, 23, 35, 35, 38, 29, 31, 43, 38, 17, 16, 17, 35, 26, 23,
    38, 36, 24, 20, 47, 8, 59, 57, 33, 34, 16, 30, 37, 27, 24, 33, 44, 23, 55, 46, 34, 54, 34, 51,
    49, 31, 27, 89, 26, 23, 36, 35, 16, 33, 45, 41, 50, 13, 32, 22, 29, 35, 41, 30, 25, 18, 65, 23,
    31, 39, 17, 54, 42, 56, 29, 34, 13, 46, 37, 29, 49, 33, 25, 26, 20, 29, 22, 32, 32, 18, 29, 23,
    22, 20, 22, 21, 20, 23, 30, 25, 22, 19, 19, 26, 68, 29, 20, 30, 52, 29, 12, 18, 24, 17, 24, 15,
    27, 26, 35, 27, 43, 23, 24, 33, 15, 63, 10, 18, 28, 51, 9, 45, 34, 16, 33, 36, 23, 31, 24, 31,
    40, 25, 35, 57, 18, 40, 15, 25, 20, 20, 31, 13, 31, 30, 48, 25, 22, 23, 18, 22, 28, 36, 21, 22,
    12, 21, 17, 22, 27, 27, 15, 25, 23, 52, 35, 23, 58, 30, 24, 43, 15, 23, 28, 23, 44, 25, 12, 25,
    11, 31, 13, 27, 32, 39, 12, 25, 23, 29, 18, 13, 19, 27, 31, 39, 33, 37, 23, 29, 33, 43, 26, 22,
    51, 39, 25, 53, 46, 28, 34, 18, 38, 51, 66, 28, 29, 43, 33, 34, 31, 34, 34, 24, 46, 21, 43, 29,
    54, 18, 25, 27, 44, 27, 33, 20, 29, 37, 36, 21, 21, 25, 29, 38, 20, 41, 37, 37, 21, 26, 20, 37,
    20, 30, 54, 55, 24, 43, 26, 81, 40, 40, 44, 14, 47, 40, 14, 17, 29, 43, 27, 17, 19, 8, 30, 19,
    32, 31, 31, 32, 34, 21, 30, 17, 18, 17, 22, 14, 42, 22, 18, 31, 19, 23, 16, 23, 14, 19, 14, 19,
    34, 11, 37, 20, 12, 21, 27, 28, 23, 9, 27, 36, 27, 21, 33, 25, 33, 27, 23, 11, 70, 13, 24, 17,
    22, 28, 36, 15, 44, 11, 20, 32, 23, 19, 19, 73, 18, 38, 39, 36, 47, 31, 22, 23, 15, 17, 14, 14,
    10, 17, 32, 3, 22, 13, 26, 21, 27, 30, 21, 22, 35, 22, 20, 25, 28, 22, 35, 22, 16, 21, 29, 29,
    34, 30, 17, 25, 6, 14, 23, 28, 25, 31, 40, 22, 33, 37, 16, 33, 24, 38, 38, 28, 25, 17, 6, 12,
    9, 9, 13, 11, 18, 10, 21, 18, 7, 9, 6, 7, 5, 11, 15, 51, 15, 10, 14, 32, 6, 10, 22, 12,
    14, 9, 11, 13, 25, 11, 22, 23, 28, 13, 40, 23, 14, 18, 14, 12, 5, 27, 18, 12, 10, 15, 21, 23,
    21, 11, 7, 9, 24, 14, 12, 12, 18, 14, 9, 13, 12, 11, 14, 20, 8, 36, 37, 6, 24, 20, 28, 23,
    11, 13, 21, 72, 13, 20, 17, 8, 19, 13, 14, 17, 7, 19, 53, 17, 16, 16, 5, 23, 11, 13, 12, 9,
    9, 5, 8, 29, 22, 35, 45, 48, 43, 14, 31, 7, 10, 10, 9, 8, 18, 19, 2, 29, 176, 7, 8, 9,
    4, 8, 5, 6, 5, 6, 8, 8, 3, 18, 3, 3, 21, 26, 9, 8, 24, 14, 10, 8, 12, 15, 21, 10,
    20, 14, 9, 6, 33, 22, 35, 27, 23, 35, 27, 36, 18, 32, 31, 28, 25, 35, 33, 33, 28, 24, 29, 30,
    31, 29, 35, 34, 28, 28, 27, 28, 27, 33, 31, 18, 26, 22, 17, 19, 12, 29, 17, 18, 20, 8, 16, 17,
    17, 11, 16, 16, 12, 14, 14, 31, 22, 26, 6, 30, 13, 25, 23, 20, 34, 16, 6, 22, 32, 9, 14, 14,
    7, 25, 6, 17, 25, 18, 23, 12, 21, 13, 29, 24, 33, 9, 20, 24, 17, 10, 22, 38, 22, 8, 31, 29,
    25, 28, 28, 25, 13, 15, 22, 26, 11, 23, 15, 12, 17, 13, 12, 21, 14, 21, 22, 11, 12, 19, 11, 25,
    24, 19, 37, 25, 31, 31, 30, 34, 22, 26, 25, 23, 17, 27, 22, 21, 21, 27, 23, 15, 18, 14, 30, 40,
    10, 38, 24, 22, 17, 32, 24, 40, 44, 26, 22, 19, 32, 21, 28, 18, 16, 18, 22, 13, 30, 5, 28, 7,
    47, 39, 46, 64, 34, 22, 22, 66, 22, 22, 28, 10, 27, 17, 17, 14, 27, 18, 11, 22, 25, 28, 23, 23,
    8, 63, 24, 32, 14, 44, 37, 31, 49, 27, 17, 21, 36, 26, 21, 26, 18, 32, 33, 31, 15, 38, 28, 23,
    29, 49, 26, 20, 27, 31, 25, 24, 23, 35, 21, 49, 30, 37, 31, 28, 28, 27, 27, 21, 45, 13, 9, 25,
    5, 19, 15, 11, 16, 14, 17, 15, 11, 15, 16, 9, 20, 32, 21, 15, 16, 15, 13, 27, 14, 17, 14, 15,
    21, 16, 11, 10, 11, 16, 13, 12, 14, 14, 16, 20, 14, 14, 19, 17, 20, 19, 18, 15, 20, 15, 23, 21,
    13, 10, 14, 11, 15, 14, 23, 17, 12, 17, 14, 9, 21, 14, 17, 18, 6, 25, 23, 17, 25, 48, 34, 29,
    34, 38, 42, 30, 50, 58, 36, 39, 28, 27, 35, 30, 34, 46, 46, 39, 51, 46, 75, 66, 20, 45, 28, 35,
    41, 43, 56, 37, 38, 51, 52, 33, 44, 37, 72, 47, 20, 80, 52, 38, 44, 39, 49, 50, 56, 62, 42, 54,
    59, 35, 35, 32, 31, 37, 43, 48, 47, 38, 71, 56, 53, 51, 25, 36, 54, 47, 71, 53, 59, 41, 42, 57,
    50, 38, 31, 27, 33, 26, 40, 42, 31, 25, 26, 47, 26, 37, 42, 15, 60, 40, 43, 48, 30, 25, 52, 28,
    41, 40, 34, 28, 40, 38, 40, 30, 35, 27, 27, 32, 44, 31, 32, 29, 31, 25, 21, 23, 25, 39, 33, 21,
    36, 21, 14, 23, 33, 27, 31, 16, 23, 21, 13, 20, 40, 13, 27, 33, 34, 31, 13, 40, 58, 24, 24, 17,
    18, 18, 21, 18, 16, 24, 15, 18, 33, 21, 13, 24, 21, 29, 31, 26, 18, 23, 22, 21, 32, 33, 24, 30,
    30, 21, 23, 29, 23, 25, 18, 10, 20, 13, 18, 28, 12, 17, 18, 20, 15, 16, 16, 25, 21, 18, 26, 17,
    22, 16, 15, 15, 25, 14, 18, 19, 16, 14, 20, 28, 13, 28, 39, 40, 29, 25, 27, 26, 18, 17, 20, 25,
    25, 22, 19, 14, 21, 22, 18, 10, 29, 24, 21, 21, 13, 15, 25, 20, 29, 22, 11, 14, 17, 17, 13, 21,
    11, 19, 18, 18, 20, 8, 21, 18, 24, 21, 15, 27, 21,
];

impl Versification {
    pub const KJV: Self = Self {
        name: "KJV",
        ot_books: OT_KJV,
        nt_books: NT_KJV,
        vm: VM_KJV,
    };
    pub const KJVA: Self = Self {
        name: "KJVA",
        ot_books: OT_KJVA,
        nt_books: NT_KJV,
        vm: VM_KJVA,
    };
    pub const NRSV: Self = Self {
        name: "NRSV",
        ot_books: OT_KJV,
        nt_books: NT_KJV,
        vm: VM_NRSV,
    };
    pub const NRSVA: Self = Self {
        name: "NRSVA",
        ot_books: OT_NRSVA,
        nt_books: NT_KJV,
        vm: VM_NRSVA,
    };
    pub const CATHOLIC: Self = Self {
        name: "Catholic",
        ot_books: OT_CATHOLIC,
        nt_books: NT_KJV,
        vm: VM_CATHOLIC,
    };
    pub const CATHOLIC2: Self = Self {
        name: "Catholic2",
        ot_books: OT_CATHOLIC2,
        nt_books: NT_KJV,
        vm: VM_CATHOLIC2,
    };
    pub const VULG: Self = Self {
        name: "Vulg",
        ot_books: OT_VULG,
        nt_books: NT_VULG,
        vm: VM_VULG,
    };
    pub const LXX: Self = Self {
        name: "LXX",
        ot_books: OT_LXX,
        nt_books: NT_KJV,
        vm: VM_LXX,
    };
    pub const ORTHODOX: Self = Self {
        name: "Orthodox",
        ot_books: OT_ORTHODOX,
        nt_books: NT_KJV,
        vm: VM_ORTHODOX,
    };
    pub const SYNODAL: Self = Self {
        name: "Synodal",
        ot_books: OT_SYNODAL,
        nt_books: NT_SYNODAL,
        vm: VM_SYNODAL,
    };
    pub const SYNODAL_PROT: Self = Self {
        name: "SynodalProt",
        ot_books: OT_KJV,
        nt_books: NT_SYNODAL,
        vm: VM_SYNODAL_PROT,
    };
    pub const LUTHER: Self = Self {
        name: "Luther",
        ot_books: OT_LUTHER,
        nt_books: NT_LUTHER,
        vm: VM_LUTHER,
    };
    pub const GERMAN: Self = Self {
        name: "German",
        ot_books: OT_GERMAN,
        nt_books: NT_KJV,
        vm: VM_GERMAN,
    };
    pub const LENINGRAD: Self = Self {
        name: "Leningrad",
        ot_books: OT_LENINGRAD,
        nt_books: NT_EMPTY,
        vm: VM_LENINGRAD,
    };
    pub const MT: Self = Self {
        name: "MT",
        ot_books: OT_MT,
        nt_books: NT_EMPTY,
        vm: VM_MT,
    };
    pub const CALVIN: Self = Self {
        name: "Calvin",
        ot_books: OT_KJV,
        nt_books: NT_KJV,
        vm: VM_CALVIN,
    };
    pub const DARBY_FR: Self = Self {
        name: "DarbyFr",
        ot_books: OT_KJV,
        nt_books: NT_KJV,
        vm: VM_DARBY_FR,
    };
    pub const SEGOND: Self = Self {
        name: "Segond",
        ot_books: OT_KJV,
        nt_books: NT_KJV,
        vm: VM_SEGOND,
    };

    pub const ALL: &'static [&'static Self] = &[&Self::KJV, &Self::KJVA, &Self::NRSV, &Self::NRSVA, &Self::CATHOLIC, &Self::CATHOLIC2, &Self::VULG, &Self::LXX, &Self::ORTHODOX, &Self::SYNODAL, &Self::SYNODAL_PROT, &Self::LUTHER, &Self::GERMAN, &Self::LENINGRAD, &Self::MT, &Self::CALVIN, &Self::DARBY_FR, &Self::SEGOND];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_all_versifications_structural_integrity() {
        for v in Versification::ALL {
            let total_chapters: usize = v
                .ot_books
                .iter()
                .chain(v.nt_books.iter())
                .map(|b| usize::from(b.chapters))
                .sum();
            assert_eq!(
                total_chapters,
                v.vm.len(),
                "Chapter count mismatch in versification {}",
                v.name
            );
            for vb in v.ot_books.iter().chain(v.nt_books.iter()) {
                assert!(
                    find_book(vb.osis).is_some(),
                    "OSIS book '{}' in versification '{}' missing from BIBLE_BOOKS",
                    vb.osis,
                    v.name
                );
            }
        }
    }

    #[test]
    fn test_expected_sword_entry_counts() {
        let expected: &[(&Versification, usize, usize)] = &[
            (&Versification::KJV, 24115, 8246),
            (&Versification::KJVA, 30028, 8246),
            (&Versification::NRSV, 24115, 8248),
            (&Versification::NRSVA, 31027, 8248),
            (&Versification::CATHOLIC, 28659, 8248),
            (&Versification::CATHOLIC2, 28773, 8248),
            (&Versification::VULG, 28985, 9714),
            (&Versification::LXX, 33031, 8253),
            (&Versification::ORTHODOX, 30667, 8253),
            (&Versification::SYNODAL, 30299, 8244),
            (&Versification::LUTHER, 28940, 8246),
        ];
        for &(v, ot_exp, nt_exp) in expected {
            assert_eq!(v.ot_entry_count(), ot_exp, "OT entry count for {}", v.name);
            assert_eq!(v.nt_entry_count(), nt_exp, "NT entry count for {}", v.name);
        }
    }

    #[test]
    fn test_versification_name_lookup_and_size_resolution() {
        assert_eq!(Versification::from_name("").unwrap().name, "KJV");
        assert_eq!(Versification::from_name("nrsv").unwrap().name, "NRSV");
        assert_eq!(Versification::from_name("NRSVA").unwrap().name, "NRSVA");
        assert_eq!(Versification::from_name("Vulgate").unwrap().name, "Vulg");
        assert!(Versification::from_name("UnknownSystem").is_none());

        let tmp = std::env::temp_dir().join(format!("spatha_v11n_res_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        // Simulate an NRSVA zText module with no Versification= line in .conf
        fs::write(tmp.join("ot.bzs"), &[]).unwrap();
        fs::write(tmp.join("ot.bzz"), &[]).unwrap();
        fs::write(tmp.join("ot.bzv"), vec![0u8; 31027 * 10]).unwrap();
        fs::write(tmp.join("nt.bzs"), &[]).unwrap();
        fs::write(tmp.join("nt.bzz"), &[]).unwrap();
        fs::write(tmp.join("nt.bzv"), vec![0u8; 8248 * 10]).unwrap();

        let resolved = Versification::resolve("", &tmp, "zText");
        assert_eq!(resolved.name, "NRSVA");

        let _ = fs::remove_dir_all(&tmp);
    }
}
