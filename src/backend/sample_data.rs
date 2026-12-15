//! Scripture text provider for Spatha Bible.

pub fn get_chapter_verses(translation: &str, book: &str, chapter: u32) -> Vec<(u32, String)> {
    let trans = translation.to_uppercase();

    // 1. Prefer real indexed SWORD Bible database (including KJV when indexed from SWORD)
    if let Some(verses) = super::bible_db::BibleDb::for_module(translation).and_then(|d| {
        let v = d.get_chapter_verses(book, chapter);
        if v.is_empty() { None } else { Some(v) }
    }) {
        return verses;
    }

    // 2. Hardcoded KJV fallback if bundled database is unavailable
    if trans == "KJV" {
        if book.eq_ignore_ascii_case("John") && chapter == 1 {
            return get_john_1_kjv();
        } else if book.eq_ignore_ascii_case("Genesis") && chapter == 1 {
            return get_genesis_1_kjv();
        } else if book.eq_ignore_ascii_case("Psalms") && chapter == 23 {
            return get_psalms_23_kjv();
        }
    }

    // If the translation is not installed or does not contain text for this passage,
    // do NOT silently substitute another translation or return placeholder ghost data.
    // Return empty so the user is shown a clear, explicit error message.
    Vec::new()
}

pub fn get_chapter_display_verses(
    translation: &str,
    book: &str,
    chapter: u32,
) -> Vec<super::bible_db::DisplayVerse> {
    if let Some(verses) = super::bible_db::BibleDb::for_module(translation).and_then(|db| {
        let v = db.get_chapter_display_verses(book, chapter);
        if v.is_empty() { None } else { Some(v) }
    }) {
        return verses;
    }

    if translation.eq_ignore_ascii_case("KJV") {
        return get_chapter_verses("KJV", book, chapter)
            .into_iter()
            .map(|(verse, text)| super::bible_db::DisplayVerse {
                verse,
                html: glib::markup_escape_text(&text).to_string(),
                poetry_level: 0,
                stanza_break: false,
            })
            .collect();
    }

    Vec::new()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PassageBlock {
    Prose(Vec<super::bible_db::DisplayVerse>),
    Poetry(Vec<super::bible_db::DisplayVerse>),
}

impl PassageBlock {
    pub fn first_verse(&self) -> Option<u32> {
        match self {
            Self::Prose(v) | Self::Poetry(v) => v.first().map(|item| item.verse),
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Self::Prose(v) | Self::Poetry(v) => v.is_empty(),
        }
    }
}

pub fn get_chapter_display_blocks(
    translation: &str,
    book: &str,
    chapter: u32,
    break_before_verses: &std::collections::HashSet<u32>,
) -> Vec<PassageBlock> {
    let verses = get_chapter_display_verses(translation, book, chapter);
    group_display_verses_into_blocks(verses, book, chapter, break_before_verses)
}

pub fn group_display_verses_into_blocks(
    verses: Vec<super::bible_db::DisplayVerse>,
    book: &str,
    chapter: u32,
    break_before_verses: &std::collections::HashSet<u32>,
) -> Vec<PassageBlock> {
    if verses.is_empty() {
        return Vec::new();
    }

    let range_starts: Option<&[u32]> = if book.eq_ignore_ascii_case("John") && chapter == 1 {
        Some(&[1, 6, 9, 14, 19, 24, 29, 35, 43])
    } else if book.eq_ignore_ascii_case("Genesis") && chapter == 1 {
        Some(&[1, 3, 6, 9, 14, 20, 24])
    } else if book.eq_ignore_ascii_case("Psalms") && chapter == 23 {
        Some(&[1, 4])
    } else {
        None
    };

    let mut blocks: Vec<PassageBlock> = Vec::new();
    let mut cur_prose: Vec<super::bible_db::DisplayVerse> = Vec::new();
    let mut cur_poetry: Vec<super::bible_db::DisplayVerse> = Vec::new();

    for v in verses {
        if v.poetry_level > 0 {
            if !cur_prose.is_empty() {
                blocks.push(PassageBlock::Prose(std::mem::take(&mut cur_prose)));
            }
            let start_new_stanza = !cur_poetry.is_empty()
                && (v.stanza_break || break_before_verses.contains(&v.verse));
            if start_new_stanza {
                blocks.push(PassageBlock::Poetry(std::mem::take(&mut cur_poetry)));
            }
            cur_poetry.push(v);
        } else {
            if !cur_poetry.is_empty() {
                blocks.push(PassageBlock::Poetry(std::mem::take(&mut cur_poetry)));
            }
            let force_break = break_before_verses.contains(&v.verse)
                || range_starts.is_some_and(|starts| starts.contains(&v.verse))
                || (range_starts.is_none() && cur_prose.len() >= 4);
            if force_break && !cur_prose.is_empty() {
                blocks.push(PassageBlock::Prose(std::mem::take(&mut cur_prose)));
            }
            cur_prose.push(v);
        }
    }

    if !cur_prose.is_empty() {
        blocks.push(PassageBlock::Prose(cur_prose));
    }
    if !cur_poetry.is_empty() {
        blocks.push(PassageBlock::Poetry(cur_poetry));
    }

    blocks
}

pub fn get_chapter_headings(
    translation: &str,
    book: &str,
    chapter: u32,
) -> Vec<super::bible_db::SectionHeading> {
    super::bible_db::BibleDb::for_module(translation)
        .map(|db| db.get_chapter_headings(book, chapter))
        .unwrap_or_default()
}

#[allow(dead_code)]
pub fn get_chapter_paragraphs(translation: &str, book: &str, chapter: u32) -> Vec<Vec<(u32, String)>> {
    let empty = std::collections::HashSet::new();
    get_chapter_paragraphs_with_breaks(translation, book, chapter, &empty)
}

#[allow(dead_code)]
pub fn get_chapter_paragraphs_with_breaks(
    translation: &str,
    book: &str,
    chapter: u32,
    break_before_verses: &std::collections::HashSet<u32>,
) -> Vec<Vec<(u32, String)>> {
    let verses = get_chapter_verses(translation, book, chapter);
    if verses.is_empty() {
        return Vec::new();
    }

    if book.eq_ignore_ascii_case("John") && chapter == 1 {
        split_by_ranges_with_breaks(
            verses,
            &[
                (1, 5),
                (6, 8),
                (9, 13),
                (14, 18),
                (19, 23),
                (24, 28),
                (29, 34),
                (35, 42),
                (43, 51),
            ],
            break_before_verses,
        )
    } else if book.eq_ignore_ascii_case("Genesis") && chapter == 1 {
        split_by_ranges_with_breaks(
            verses,
            &[
                (1, 2),
                (3, 5),
                (6, 8),
                (9, 13),
                (14, 19),
                (20, 23),
                (24, 31),
            ],
            break_before_verses,
        )
    } else if book.eq_ignore_ascii_case("Psalms") && chapter == 23 {
        split_by_ranges_with_breaks(verses, &[(1, 3), (4, 6)], break_before_verses)
    } else {
        let mut paras = Vec::new();
        let mut cur = Vec::new();
        for (v, text) in verses {
            if break_before_verses.contains(&v) && !cur.is_empty() {
                paras.push(std::mem::take(&mut cur));
            }
            cur.push((v, text));
            if cur.len() >= 4 {
                paras.push(std::mem::take(&mut cur));
            }
        }
        if !cur.is_empty() {
            paras.push(cur);
        }
        paras
    }
}

fn split_by_ranges_with_breaks(
    verses: Vec<(u32, String)>,
    ranges: &[(u32, u32)],
    break_before_verses: &std::collections::HashSet<u32>,
) -> Vec<Vec<(u32, String)>> {
    let mut result = Vec::new();
    let mut verse_map: std::collections::HashMap<u32, String> = verses.into_iter().collect();

    for &(start, end) in ranges {
        let mut para = Vec::new();
        for v in start..=end {
            if break_before_verses.contains(&v) && !para.is_empty() {
                result.push(std::mem::take(&mut para));
            }
            if let Some(text) = verse_map.remove(&v) {
                para.push((v, text));
            }
        }
        if !para.is_empty() {
            result.push(para);
        }
    }

    if !verse_map.is_empty() {
        let mut remaining: Vec<(u32, String)> = verse_map.into_iter().collect();
        remaining.sort_by_key(|&(v, _)| v);
        let mut para = Vec::new();
        for (v, text) in remaining {
            if break_before_verses.contains(&v) && !para.is_empty() {
                result.push(std::mem::take(&mut para));
            }
            para.push((v, text));
        }
        if !para.is_empty() {
            result.push(para);
        }
    }

    result
}

fn get_john_1_kjv() -> Vec<(u32, String)> {
    vec![
        (1, "In the beginning was the Word, and the Word was with God, and the Word was God.".into()),
        (2, "The same was in the beginning with God.".into()),
        (3, "All things were made by him; and without him was not any thing made that was made.".into()),
        (4, "In him was life; and the life was the light of men.".into()),
        (5, "And the light shineth in darkness; and the darkness comprehended it not.".into()),
        (6, "There was a man sent from God, whose name was John.".into()),
        (7, "The same came for a witness, to bear witness of the Light, that all men through him might believe.".into()),
        (8, "He was not that Light, but was sent to bear witness of that Light.".into()),
        (9, "That was the true Light, which lighteth every man that cometh into the world.".into()),
        (10, "He was in the world, and the world was made by him, and the world knew him not.".into()),
        (11, "He came unto his own, and his own received him not.".into()),
        (12, "But as many as received him, to them gave he power to become the sons of God, even to them that believe on his name:".into()),
        (13, "Which were born, not of blood, nor of the will of the flesh, nor of the will of man, but of God.".into()),
        (14, "And the Word was made flesh, and dwelt among us, (and we beheld his glory, the glory as of the only begotten of the Father,) full of grace and truth.".into()),
        (15, "John bare witness of him, and cried, saying, This was he of whom I spake, He that cometh after me is preferred before me: for he was before me.".into()),
        (16, "And of his fulness have all we received, and grace for grace.".into()),
        (17, "For the law was given by Moses, but grace and truth came by Jesus Christ.".into()),
        (18, "No man hath seen God at any time, the only begotten Son, which is in the bosom of the Father, he hath declared him.".into()),
        (19, "And this is the record of John, when the Jews sent priests and Levites from Jerusalem to ask him, Who art thou?".into()),
        (20, "And he confessed, and denied not; but confessed, I am not the Christ.".into()),
        (21, "And they asked him, What then? Art thou Elias? And he saith, I am not. Art thou that prophet? And he answered, No.".into()),
        (22, "Then said they unto him, Who art thou? that we may give an answer to them that sent us. What sayest thou of thyself?".into()),
        (23, "He said, I am the voice of one crying in the wilderness, Make straight the way of the Lord, as said the prophet Esaias.".into()),
        (24, "And they which were sent were of the Pharisees.".into()),
        (25, "And they asked him, and said unto him, Why baptizest thou then, if thou be not that Christ, nor Elias, neither that prophet?".into()),
        (26, "John answered them, saying, I baptize with water: but there standeth one among you, whom ye know not;".into()),
        (27, "He it is, who coming after me is preferred before me, whose shoe's latchet I am not worthy to unloose.".into()),
        (28, "These things were done in Bethabara beyond Jordan, where John was baptizing.".into()),
        (29, "The next day John seeth Jesus coming unto him, and saith, Behold the Lamb of God, which taketh away the sin of the world.".into()),
        (30, "This is he of whom I said, After me cometh a man which is preferred before me: for he was before me.".into()),
        (31, "And I knew him not: but that he should be made manifest to Israel, therefore am I come baptizing with water.".into()),
        (32, "And John bare record, saying, I saw the Spirit descending from heaven like a dove, and it abode upon him.".into()),
        (33, "And I knew him not: but he that sent me to baptize with water, the same said unto me, Upon whom thou shalt see the Spirit descending, and remaining on him, the same is he which baptizeth with the Holy Ghost.".into()),
        (34, "And I saw, and bare record that this is the Son of God.".into()),
        (35, "Again the next day after John stood, and two of his disciples;".into()),
        (36, "And looking upon Jesus as he walked, he saith, Behold the Lamb of God!".into()),
        (37, "And the two disciples heard him speak, and they followed Jesus.".into()),
        (38, "Then Jesus turned, and saw them following, and saith unto them, What seek ye? They said unto him, Rabbi, (which is to say, being interpreted, Master,) where dwellest thou?".into()),
        (39, "He saith unto them, Come and see. They came and saw where he dwelt, and abode with him that day: for it was about the tenth hour.".into()),
        (40, "One of the two which heard John speak, and followed him, was Andrew, Simon Peter's brother.".into()),
        (41, "He first findeth his own brother Simon, and saith unto him, We have found the Messias, which is, being interpreted, the Christ.".into()),
        (42, "And he brought him to Jesus. And when Jesus beheld him, he said, Thou art Simon the son of Jona: thou shalt be called Cephas, which is by interpretation, A stone.".into()),
        (43, "The day following Jesus would go forth into Galilee, and findeth Philip, and saith unto him, Follow me.".into()),
        (44, "Now Philip was of Bethsaida, the city of Andrew and Peter.".into()),
        (45, "Philip findeth Nathanael, and saith unto him, We have found him, of whom Moses in the law, and the prophets, did write, Jesus of Nazareth, the son of Joseph.".into()),
        (46, "And Nathanael said unto him, Can there any good thing come out of Nazareth? Philip saith unto him, Come and see.".into()),
        (47, "Jesus saw Nathanael coming to him, and saith of him, Behold an Israelite indeed, in whom is no guile!".into()),
        (48, "Nathanael saith unto him, Whence knowest thou me? Jesus answered and said unto him, Before that Philip called thee, when thou wast under the fig tree, I saw thee.".into()),
        (49, "Nathanael answered and saith unto him, Rabbi, thou art the Son of God; thou art the King of Israel.".into()),
        (50, "Jesus answered and said unto him, Because I said unto thee, I saw thee under the fig tree, believest thou? thou shalt see greater things than these.".into()),
        (51, "And he saith unto him, Verily, verily, I say unto you, Hereafter ye shall see heaven open, and the angels of God ascending and descending upon the Son of man.".into()),
    ]
}


fn get_genesis_1_kjv() -> Vec<(u32, String)> {
    vec![
        (1, "In the beginning God created the heaven and the earth.".into()),
        (2, "And the earth was without form, and void; and darkness was upon the face of the deep. And the Spirit of God moved upon the face of the waters.".into()),
        (3, "And God said, Let there be light: and there was light.".into()),
        (4, "And God saw the light, that it was good: and God divided the light from the darkness.".into()),
        (5, "And God called the light Day, and the darkness he called Night. And the evening and the morning were the first day.".into()),
        (6, "And God said, Let there be a firmament in the midst of the waters, and let it divide the waters from the waters.".into()),
        (7, "And God made the firmament, and divided the waters which were under the firmament from the waters which were above the firmament: and it was so.".into()),
        (8, "And God called the firmament Heaven. And the evening and the morning were the second day.".into()),
        (9, "And God said, Let the waters under the heaven be gathered together unto one place, and let the dry land appear: and it was so.".into()),
        (10, "And God called the dry land Earth; and the gathering together of the waters called he Seas: and God saw that it was good.".into()),
        (11, "And God said, Let the earth bring forth grass, the herb yielding seed, and the fruit tree yielding fruit after his kind, whose seed is in itself, upon the earth: and it was so.".into()),
        (12, "And the earth brought forth grass, and herb yielding seed after his kind, and the tree yielding fruit, whose seed was in itself, after his kind: and God saw that it was good.".into()),
        (13, "And the evening and the morning were the third day.".into()),
        (14, "And God said, Let there be lights in the firmament of the heaven to divide the day from the night; and let them be for signs, and for seasons, and for days, and years:".into()),
        (15, "And let them be for lights in the firmament of the heaven to give light upon the earth: and it was so.".into()),
        (16, "And God made two great lights; the greater light to rule the day, and the lesser light to rule the night: he made the stars also.".into()),
        (17, "And God set them in the firmament of the heaven to give light upon the earth,".into()),
        (18, "And to rule over the day and over the night, and to divide the light from the darkness: and God saw that it was good.".into()),
        (19, "And the evening and the morning were the fourth day.".into()),
        (20, "And God said, Let the waters bring forth abundantly the moving creature that hath life, and fowl that may fly above the earth in the open firmament of heaven.".into()),
        (21, "And God created great whales, and every living creature that moveth, which the waters brought forth abundantly, after their kind, and every winged fowl after his kind: and God saw that it was good.".into()),
        (22, "And God blessed them, saying, Be fruitful, and multiply, and fill the waters in the seas, and let fowl multiply in the earth.".into()),
        (23, "And the evening and the morning were the fifth day.".into()),
        (24, "And God said, Let the earth bring forth the living creature after his kind, cattle, and creeping thing, and beast of the earth after his kind: and it was so.".into()),
        (25, "And God made the beast of the earth after his kind, and cattle after their kind, and every thing that creepeth upon the earth after his kind: and God saw that it was good.".into()),
        (26, "And God said, Let us make man in our image, after our likeness: and let them have dominion over the fish of the sea, and over the fowl of the air, and over the cattle, and over all the earth, and over every creeping thing that creepeth upon the earth.".into()),
        (27, "So God created man in his own image, in the image of God created he him; male and female created he them.".into()),
        (28, "And God blessed them, and God said unto them, Be fruitful, and multiply, and replenish the earth, and subdue it: and have dominion over the fish of the sea, and over the fowl of the air, and over every living thing that moveth upon the earth.".into()),
        (29, "And God said, Behold, I have given you every herb bearing seed, which is upon the face of all the earth, and every tree, in the which is the fruit of a tree yielding seed; to you it shall be for meat.".into()),
        (30, "And to every beast of the earth, and to every fowl of the air, and to every thing that creepeth upon the earth, wherein there is life, I have given every green herb for meat: and it was so.".into()),
        (31, "And God saw every thing that he had made, and, behold, it was very good. And the evening and the morning were the sixth day.".into()),
    ]
}


fn get_psalms_23_kjv() -> Vec<(u32, String)> {
    vec![
        (1, "The LORD is my shepherd; I shall not want.".into()),
        (2, "He maketh me to lie down in green pastures: he leadeth me beside the still waters.".into()),
        (3, "He restoreth my soul: he leadeth me in the paths of righteousness for his name's sake.".into()),
        (4, "Yea, though I walk through the valley of the shadow of death, I will fear no evil: for thou art with me; thy rod and thy staff they comfort me.".into()),
        (5, "Thou preparest a table before me in the presence of mine enemies: thou anointest my head with oil; my cup runneth over.".into()),
        (6, "Surely goodness and mercy shall follow me all the days of my life: and I will dwell in the house of the LORD for ever.".into()),
    ]
}

