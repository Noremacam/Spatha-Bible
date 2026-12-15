//! CrossWire SWORD module decryption (`Sapphire` II stream cipher + `SWCipher` key personalization),
//! `UnlockInfo` parsing, and fast cipher-key verification.

use flate2::read::ZlibDecoder;
use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use super::bible_db::{find_compressed_triplet, SwordModuleData};

/// Lookup table used by `SWCipher::personalize` (exact order from CrossWire `swcipher.cpp`).
const LATS: [u8; 62] = [
    b'b', b'c', b'e', b'a', b'f', b'g', b'i', b'j', b'k', b'l',
    b'h', b'm', b'p', b'q', b'B', b'r', b'H', b'o', b's', b't',
    b'T', b'u', b'w', b'x', b'y', b'A', b'd', b'C', b'D', b'z',
    b'E', b'F', b'I', b'J', b'K', b'G', b'L', b'N', b'O', b'7',
    b'P', b'Q', b'M', b'R', b'S', b'U', b'V', b'W', b'X', b'Y',
    b'9', b'0', b'1', b'2', b'Z', b'3', b'6', b'4', b'n', b'8',
    b'v', b'5',
];

/// Rust implementation of Michael Paul Johnson's Sapphire II stream cipher,
/// matching CrossWire SWORD's `sapphire.cpp` byte-for-byte.
#[derive(Clone)]
pub struct Sapphire {
    cards: [u8; 256],
    rotor: u8,
    ratchet: u8,
    avalanche: u8,
    last_plain: u8,
    last_cipher: u8,
}

impl Sapphire {
    pub fn new(key: &[u8]) -> Self {
        let mut s = Self {
            cards: [0; 256],
            rotor: 0,
            ratchet: 0,
            avalanche: 0,
            last_plain: 0,
            last_cipher: 0,
        };
        s.initialize(key);
        s
    }

    fn hash_init(&mut self) {
        self.rotor = 1;
        self.ratchet = 3;
        self.avalanche = 5;
        self.last_plain = 7;
        self.last_cipher = 11;
        for i in 0..256 {
            self.cards[i] = (255 - i) as u8;
        }
    }

    fn keyrand(
        &mut self,
        limit: usize,
        user_key: &[u8],
        rsum: &mut u8,
        keypos: &mut usize,
    ) -> u8 {
        if limit == 0 {
            return 0;
        }
        let mut retry_limiter = 0u32;
        let mut mask = 1usize;
        while mask < limit {
            mask = (mask << 1) + 1;
        }
        loop {
            *rsum = self.cards[*rsum as usize].wrapping_add(user_key[*keypos]);
            *keypos += 1;
            if *keypos >= user_key.len() {
                *keypos = 0;
                *rsum = rsum.wrapping_add(user_key.len() as u8);
            }
            let mut u = mask & (*rsum as usize);
            retry_limiter += 1;
            if retry_limiter > 11 {
                u %= limit;
            }
            if u <= limit {
                return u as u8;
            }
        }
    }

    pub fn initialize(&mut self, key: &[u8]) {
        if key.is_empty() {
            self.hash_init();
            return;
        }
        // SWORD's Sapphire::initialize accepts unsigned char keysize (0..=255).
        let user_key = &key[..key.len().min(255)];

        for i in 0..256 {
            self.cards[i] = i as u8;
        }

        let mut rsum = 0u8;
        let mut keypos = 0usize;
        for i in (0..=255).rev() {
            let toswap = self.keyrand(i, user_key, &mut rsum, &mut keypos) as usize;
            self.cards.swap(i, toswap);
        }

        self.rotor = self.cards[1];
        self.ratchet = self.cards[3];
        self.avalanche = self.cards[5];
        self.last_plain = self.cards[7];
        self.last_cipher = self.cards[rsum as usize];
    }

    pub fn burn(&mut self) {
        self.cards.fill(0);
        self.rotor = 0;
        self.ratchet = 0;
        self.avalanche = 0;
        self.last_plain = 0;
        self.last_cipher = 0;
    }

    #[inline]
    fn step_state(&mut self) {
        let old_rotor = self.rotor;
        self.rotor = self.rotor.wrapping_add(1);
        self.ratchet = self.ratchet.wrapping_add(self.cards[old_rotor as usize]);

        let swaptemp = self.cards[self.last_cipher as usize];
        self.cards[self.last_cipher as usize] = self.cards[self.ratchet as usize];
        self.cards[self.ratchet as usize] = self.cards[self.last_plain as usize];
        self.cards[self.last_plain as usize] = self.cards[self.rotor as usize];
        self.cards[self.rotor as usize] = swaptemp;
        self.avalanche = self.avalanche.wrapping_add(self.cards[swaptemp as usize]);
    }

    #[inline]
    fn output_mask(&self) -> u8 {
        let idx1 = self.cards[self.ratchet as usize].wrapping_add(self.cards[self.rotor as usize]);
        let idx2_inner = self.cards[self.last_plain as usize]
            .wrapping_add(self.cards[self.last_cipher as usize])
            .wrapping_add(self.cards[self.avalanche as usize]);
        let idx2 = self.cards[idx2_inner as usize];
        self.cards[idx1 as usize] ^ self.cards[idx2 as usize]
    }

    #[inline]
    pub fn encrypt_byte(&mut self, b: u8) -> u8 {
        self.step_state();
        self.last_cipher = b ^ self.output_mask();
        self.last_plain = b;
        self.last_cipher
    }

    #[inline]
    pub fn decrypt_byte(&mut self, b: u8) -> u8 {
        self.step_state();
        self.last_plain = b ^ self.output_mask();
        self.last_cipher = b;
        self.last_plain
    }
}

impl Drop for Sapphire {
    fn drop(&mut self) {
        self.burn();
    }
}

/// High-level SWORD cipher matching `SWCipher` + `CipherFilter`.
#[derive(Clone)]
pub struct SWCipher {
    master: Sapphire,
}

impl SWCipher {
    pub fn new(key: &str) -> Self {
        let resolved = Self::personalize(key, false);
        Self {
            master: Sapphire::new(resolved.as_bytes()),
        }
    }

    /// Exact port of CrossWire `SWCipher::personalize`.
    /// Unwraps personalized 5-segment unlock keys (e.g. `ABCD-...-...-...-XXXX`)
    /// into the underlying module cipher key, or returns `buf` verbatim when not personalized.
    pub fn personalize(buf: &str, encode: bool) -> String {
        let mut char_hash = [0i32; 256];
        for (idx, &ch) in LATS.iter().enumerate() {
            char_hash[ch as usize] = idx as i32;
        }

        let mut segs: [Vec<u8>; 5] = Default::default();
        let mut segn = 0usize;
        for &b in buf.as_bytes() {
            if segn >= 5 {
                break;
            }
            if b == b'-' {
                segn += 1;
            } else {
                segs[segn].push(b);
            }
        }

        let chk_sum = segs[4].clone();
        if segs[4].len() < 5 {
            segs[4].resize(4, 0);
        }

        let mut result: Vec<u8> = Vec::with_capacity(buf.len());
        let seg0 = segs[0].clone();

        for i in 0..4 {
            let mut csum: i32 = 0;
            let limit = segs[i].len().min(seg0.len());
            for j in 0..limit {
                let hash = char_hash[segs[i][j] as usize];
                let mut obfus_hash = char_hash[seg0[j % seg0.len()] as usize];
                if encode {
                    obfus_hash = hash - if i != 0 { obfus_hash } else { 0 };
                    if obfus_hash < 0 {
                        obfus_hash += 62;
                    }
                } else {
                    obfus_hash = hash + if i != 0 { obfus_hash } else { 0 };
                    obfus_hash %= 62;
                }
                if i != 0 {
                    segs[i][j] = LATS[obfus_hash as usize];
                }
                csum += if encode { obfus_hash } else { hash };
            }
            segs[4][i] = LATS[(csum % 62) as usize];
            if !result.is_empty() {
                result.push(b'-');
            }
            if encode || i != 0 {
                result.extend_from_slice(&segs[i]);
            }
        }

        if encode {
            result.push(b'-');
            result.extend_from_slice(&segs[4]);
        }

        if !encode && chk_sum != segs[4] {
            buf.to_string()
        } else {
            String::from_utf8_lossy(&result).into_owned()
        }
    }

    /// Decrypts a single SWORD entry or compressed block.
    /// Matches `CipherFilter::processText` which skips buffers of length `<= 2`.
    pub fn decrypt_block(&self, data: &[u8]) -> Vec<u8> {
        if data.len() <= 2 {
            return data.to_vec();
        }
        let mut work = self.master.clone();
        let mut out = Vec::with_capacity(data.len());
        for &b in data {
            out.push(work.decrypt_byte(b));
        }
        out
    }

    /// Encrypts a single SWORD entry or compressed block (useful for tests & round-trips).
    #[allow(dead_code)]
    pub fn encrypt_block(&self, data: &[u8]) -> Vec<u8> {
        if data.len() <= 2 {
            return data.to_vec();
        }
        let mut work = self.master.clone();
        let mut out = Vec::with_capacity(data.len());
        for &b in data {
            out.push(work.encrypt_byte(b));
        }
        out
    }
}

/// Cleaned plain-text instructions and optional publisher purchase URL extracted from `UnlockInfo` / `About`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnlockInfoDetails {
    pub text: String,
    pub url: Option<String>,
}

/// Parses SWORD `.conf` `UnlockInfo` / `UnlockURL` / `About` text, extracting the first
/// safe `http://` or `https://` URL and stripping HTML/RTF tags for GTK display.
pub fn parse_unlock_info(raw: &str) -> UnlockInfoDetails {
    let url = extract_first_safe_url(raw);
    let text = clean_unlock_text(raw);
    UnlockInfoDetails { text, url }
}

fn is_safe_http_url(candidate: &str) -> bool {
    let lower = candidate.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://"))
        && !candidate.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn extract_first_safe_url(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();

    // 1. Check `href="..."` / `href='...'` attributes first.
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find("href=") {
        let after = &raw[search_from + rel + 5..];
        let trimmed = after.trim_start();
        let candidate = if let Some(rest) = trimmed.strip_prefix('"') {
            rest.split('"').next()
        } else if let Some(rest) = trimmed.strip_prefix('\'') {
            rest.split('\'').next()
        } else {
            trimmed.split(|c: char| c.is_whitespace() || c == '>').next()
        };
        if let Some(url) = candidate.map(str::trim).filter(|u| is_safe_http_url(u)) {
            return Some(url.to_string());
        }
        search_from += rel + 5;
    }

    // 2. Fallback: look for bare http(s):// URLs, stopping before whitespace, quotes, or RTF `\par`.
    for scheme in ["https://", "http://"] {
        if let Some(start) = lower.find(scheme) {
            let rest = &raw[start..];
            let mut end = rest.len();
            for (idx, ch) in rest.char_indices() {
                if ch.is_whitespace()
                    || matches!(ch, '"' | '\'' | '<' | '>' | ')' | ']' | '\\')
                {
                    end = idx;
                    break;
                }
            }
            let candidate = rest[..end].trim_end_matches(|c| matches!(c, '.' | ',' | ';'));
            if is_safe_http_url(candidate) {
                return Some(candidate.to_string());
            }
        }
    }

    None
}

fn strip_anchor_elements(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(pos) = find_ascii_ci_anchor_start(rest) {
        out.push_str(&rest[..pos]);
        let after_open = &rest[pos..];
        let lower_after = after_open.to_ascii_lowercase();
        if let Some(close_rel) = lower_after.find("</a>") {
            out.push(' ');
            rest = &after_open[close_rel + 4..];
        } else if let Some(gt_rel) = after_open.find('>') {
            out.push(' ');
            rest = &after_open[gt_rel + 1..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn find_ascii_ci_anchor_start(s: &str) -> Option<usize> {
    let lower = s.to_ascii_lowercase();
    let mut offset = 0usize;
    while let Some(rel) = lower[offset..].find("<a") {
        let abs = offset + rel;
        let next_byte = lower.as_bytes().get(abs + 2).copied();
        if matches!(next_byte, Some(b' ' | b'\t' | b'\r' | b'\n' | b'>')) {
            return Some(abs);
        }
        offset = abs + 2;
    }
    None
}

fn strip_bare_urls(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    loop {
        let lower = rest.to_ascii_lowercase();
        let next_https = lower.find("https://");
        let next_http = lower.find("http://");
        let pos = match (next_https, next_http) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let Some(start) = pos else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..start]);
        let url_tail = &rest[start..];
        let mut end = url_tail.len();
        for (idx, ch) in url_tail.char_indices() {
            if ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | ')' | ']') {
                end = idx;
                break;
            }
        }
        out.push(' ');
        rest = &url_tail[end..];
    }
    out
}

fn clean_unlock_text(raw: &str) -> String {
    // Replace RTF paragraph markers and HTML breaks with spaces.
    let pre = raw
        .replace("\\pard", " ")
        .replace("\\par", " ")
        .replace("<br/>", " ")
        .replace("<br />", " ")
        .replace("<br>", " ");

    // Strip full `<a ...>...</a>` elements and any bare URLs since the link is shown as a dedicated button.
    let without_anchors = strip_anchor_elements(&pre);
    let without_urls = strip_bare_urls(&without_anchors);

    // Strip any remaining HTML tags.
    let mut stripped = String::with_capacity(without_urls.len());
    let mut in_tag = false;
    for ch in without_urls.chars() {
        if ch == '<' {
            in_tag = true;
            stripped.push(' ');
        } else if ch == '>' {
            in_tag = false;
            stripped.push(' ');
        } else if !in_tag {
            stripped.push(ch);
        }
    }

    let decoded = stripped
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ");

    // Drop decorative asterisk border runs (`***`) and stray leading `*`.
    let cleaned_words: Vec<&str> = decoded
        .split_whitespace()
        .filter(|w| !w.chars().all(|c| c == '*'))
        .collect();

    let mut joined = cleaned_words.join(" ").trim().to_string();
    if joined.ends_with(':') {
        joined.pop();
        let trimmed = joined.trim_end();
        joined = trimmed.to_string();
        if !joined.is_empty() && !joined.ends_with(['.', '!', '?']) {
            joined.push('.');
        }
    }

    if joined.chars().count() > 240 {
        let mut cut = joined
            .char_indices()
            .nth(240)
            .map(|(idx, _)| idx)
            .unwrap_or(joined.len());
        if let Some(space_idx) = joined[..cut].rfind(' ') {
            if space_idx > 120 {
                cut = space_idx;
            }
        }
        joined.truncate(cut);
        joined = joined.trim_end().to_string();
        if !joined.ends_with('…') {
            joined.push('…');
        }
    }

    joined
}

const MAX_VERIFY_Z_BLOCK_BYTES: u64 = 8 * 1024 * 1024;
const MAX_VERIFY_Z_SIZE: u64 = 128 * 1024 * 1024;
const MAX_VERIFY_RAW_ENTRY_BYTES: usize = 512 * 1024;

/// Verifies that `key` successfully decrypts the on-disk SWORD module data without building the full DB.
pub(crate) fn verify_module_cipher_key(
    mod_data: &SwordModuleData,
    key: &str,
) -> Result<(), String> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err("Unlock key cannot be empty".to_string());
    }
    if trimmed.contains('\r') || trimmed.contains('\n') || trimmed.contains('\0') {
        return Err("Unlock key contains invalid control characters".to_string());
    }

    let cipher = SWCipher::new(trimmed);
    let drv_lower = mod_data.driver.to_ascii_lowercase();

    match drv_lower.as_str() {
        "ztext" | "ztext4" | "zcom" | "zcom4" => verify_compressed_module(&mod_data.data_dir, &cipher),
        "rawtext" | "rawtext4" | "rawcom" | "rawcom4" => {
            let is_4byte = matches!(drv_lower.as_str(), "rawtext4" | "rawcom4");
            verify_raw_module(&mod_data.data_dir, is_4byte, &mod_data.encoding, &cipher)
        }
        _ => Err(format!("Unsupported SWORD driver '{}' for decryption", mod_data.driver)),
    }
}

fn verify_compressed_module(data_dir: &Path, cipher: &SWCipher) -> Result<(), String> {
    let mut verified_blocks = 0usize;

    for prefix in ["ot", "nt"] {
        let Some((bzs_path, _bzv_path, bzz_path)) = find_compressed_triplet(data_dir, prefix) else {
            continue;
        };
        let bzs_meta = fs::metadata(&bzs_path).map_err(|e| e.to_string())?;
        let bzz_meta = fs::metadata(&bzz_path).map_err(|e| e.to_string())?;
        if bzs_meta.len() > MAX_VERIFY_Z_BLOCK_BYTES || bzz_meta.len() > MAX_VERIFY_Z_SIZE {
            return Err("Security violation: Module data file exceeds verification limit".to_string());
        }
        if bzs_meta.len() < 12 || bzz_meta.len() == 0 {
            continue;
        }

        let bzs_bytes = fs::read(&bzs_path).map_err(|e| e.to_string())?;
        let mut z_file = File::open(&bzz_path).map_err(|e| e.to_string())?;
        let z_len = bzz_meta.len();
        let num_blocks = bzs_bytes.len() / 12;

        let mut checked_in_testament = 0usize;
        for i in 0..num_blocks {
            if checked_in_testament >= 3 {
                break;
            }
            let chunk = &bzs_bytes[i * 12..(i + 1) * 12];
            let offset = u32::from_le_bytes(chunk[0..4].try_into().unwrap()) as u64;
            let size = u32::from_le_bytes(chunk[4..8].try_into().unwrap()) as u64;
            if size <= 2 || size > MAX_VERIFY_Z_BLOCK_BYTES || offset.saturating_add(size) > z_len {
                continue;
            }

            z_file.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
            let mut comp_buf = vec![0u8; size as usize];
            z_file.read_exact(&mut comp_buf).map_err(|e| e.to_string())?;

            let dec = cipher.decrypt_block(&comp_buf);
            let mut decoder = ZlibDecoder::new(&dec[..]);
            let mut uncomp = Vec::new();
            let mut bounded = Read::take(&mut decoder, MAX_VERIFY_Z_BLOCK_BYTES + 1);
            if bounded.read_to_end(&mut uncomp).is_err()
                || uncomp.is_empty()
                || uncomp.len() as u64 > MAX_VERIFY_Z_BLOCK_BYTES
            {
                return Err("Invalid unlock key (decryption failed)".to_string());
            }

            checked_in_testament += 1;
            verified_blocks += 1;
        }
    }

    if verified_blocks == 0 {
        return Err("No encrypted data blocks found to verify unlock key".to_string());
    }
    Ok(())
}

fn verify_raw_module(
    data_dir: &Path,
    is_4byte_len: bool,
    encoding: &str,
    cipher: &SWCipher,
) -> Result<(), String> {
    let record_size = if is_4byte_len { 8 } else { 6 };
    let require_utf8 = encoding.trim().is_empty()
        || encoding.eq_ignore_ascii_case("utf-8")
        || encoding.eq_ignore_ascii_case("utf8");

    let mut sampled: Vec<Vec<u8>> = Vec::new();
    let mut fallback_samples: Vec<Vec<u8>> = Vec::new();

    for prefix in ["ot", "nt"] {
        let data_path = data_dir.join(prefix);
        let vss_path = data_dir.join(format!("{}.vss", prefix));
        if !data_path.exists() || !vss_path.exists() {
            continue;
        }
        let vss_meta = fs::metadata(&vss_path).map_err(|e| e.to_string())?;
        if vss_meta.len() > MAX_VERIFY_Z_BLOCK_BYTES {
            return Err("Security violation: .vss index exceeds verification limit".to_string());
        }
        let vss_bytes = fs::read(&vss_path).map_err(|e| e.to_string())?;
        let data_file = File::open(&data_path).map_err(|e| e.to_string())?;
        let data_len = data_file.metadata().map(|m| m.len()).unwrap_or(0);
        let mut reader = BufReader::new(data_file);

        let num_entries = vss_bytes.len() / record_size;
        for idx in 0..num_entries {
            if sampled.len() >= 10 {
                break;
            }
            let chunk = &vss_bytes[idx * record_size..(idx + 1) * record_size];
            let v_off = u32::from_le_bytes(chunk[0..4].try_into().unwrap()) as u64;
            let v_len = if is_4byte_len {
                u32::from_le_bytes(chunk[4..8].try_into().unwrap()) as usize
            } else {
                u16::from_le_bytes(chunk[4..6].try_into().unwrap()) as usize
            };

            if v_len <= 2 || v_len > MAX_VERIFY_RAW_ENTRY_BYTES {
                continue;
            }
            if v_off.saturating_add(v_len as u64) > data_len {
                continue;
            }
            if v_len >= 16 || fallback_samples.len() < 10 {
                reader.seek(SeekFrom::Start(v_off)).map_err(|e| e.to_string())?;
                let mut buf = vec![0u8; v_len];
                reader.read_exact(&mut buf).map_err(|e| e.to_string())?;
                if v_len >= 16 {
                    sampled.push(buf);
                } else {
                    fallback_samples.push(buf);
                }
            }
        }
    }

    let entries = if !sampled.is_empty() {
        sampled
    } else {
        fallback_samples
    };

    if entries.is_empty() {
        return Err("No encrypted verse entries found to verify unlock key".to_string());
    }

    for enc_buf in entries {
        let dec = cipher.decrypt_block(&enc_buf);
        let trimmed = match dec.iter().position(|&b| b == 0) {
            Some(pos) => &dec[..pos],
            None => &dec[..],
        };
        if trimmed.is_empty() {
            return Err("Invalid unlock key (decryption failed)".to_string());
        }
        if require_utf8 && std::str::from_utf8(trimmed).is_err() {
            return Err("Invalid unlock key (decryption failed)".to_string());
        }
        let bad_ctrl = trimmed
            .iter()
            .filter(|&&b| matches!(b, 0x00..=0x08 | 0x0E..=0x1F | 0x7F))
            .count();
        if bad_ctrl * 50 >= trimmed.len() {
            return Err("Invalid unlock key (decryption failed)".to_string());
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sapphire_sparv1909_golden_vector() {
        let cipher = SWCipher::new("SpaRV1909");
        // Real first 8 bytes of ot.bzz block 0 from CrossWire SpaRV1909.zip
        let ciphertext = [0x89u8, 0x87, 0x65, 0x22, 0x32, 0x2a, 0x41, 0xa8];
        let expected_zlib_prefix = [0x78u8, 0x9c, 0xb3, 0xc9, 0xcd, 0xcc, 0x49, 0x2d];

        let decrypted = cipher.decrypt_block(&ciphertext);
        assert_eq!(decrypted, expected_zlib_prefix);

        let re_encrypted = cipher.encrypt_block(&expected_zlib_prefix);
        assert_eq!(re_encrypted, ciphertext);
    }

    #[test]
    fn test_short_buffer_passthrough() {
        let cipher = SWCipher::new("AnySecretKey");
        assert_eq!(cipher.decrypt_block(&[]), Vec::<u8>::new());
        assert_eq!(cipher.decrypt_block(&[0x41]), vec![0x41]);
        assert_eq!(cipher.decrypt_block(&[0x41, 0x42]), vec![0x41, 0x42]);
        assert_eq!(cipher.encrypt_block(&[0x41, 0x42]), vec![0x41, 0x42]);
    }

    #[test]
    fn test_swcipher_personalize_roundtrip_and_passthrough() {
        // Non-personalized plain key passes through untouched
        assert_eq!(SWCipher::personalize("SpaRV1909", false), "SpaRV1909");
        assert_eq!(SWCipher::personalize("1234abcd5678efgh", false), "1234abcd5678efgh");

        // Personalized 5-segment key encode -> decode round-trip
        let raw_with_seed = "ABCD-1234-efGH-9012";
        let encoded = SWCipher::personalize(raw_with_seed, true);
        assert_ne!(encoded, raw_with_seed);
        assert_eq!(encoded.split('-').count(), 5);
        assert_eq!(SWCipher::personalize(&encoded, false), "1234-efGH-9012");

        // Tampered checksum falls back to returning input verbatim
        let mut tampered = encoded.clone();
        let last = tampered.pop().unwrap();
        tampered.push(if last == 'b' { 'c' } else { 'b' });
        assert_eq!(SWCipher::personalize(&tampered, false), tampered);
    }

    #[test]
    fn test_parse_unlock_info_variants() {
        let net = r#"Please visit the online store of bible.org to purchase an unlock key: <a href="https://store.bible.org/store/product/108">NET Bible, CrossWire Bible Society - SWORD Module</a>"#;
        let parsed_net = parse_unlock_info(net);
        assert_eq!(
            parsed_net.url.as_deref(),
            Some("https://store.bible.org/store/product/108")
        );
        assert_eq!(
            parsed_net.text,
            "Please visit the online store of bible.org to purchase an unlock key."
        );
        assert!(!parsed_net.text.contains("<a"));
        assert!(!parsed_net.text.contains("https://"));

        let na28 = r#"Please visit the online store of the German Bible Society to purchase an unlock key: <a href="https://www.die-bibel.de/en/shop/digitale-produkte/na28-app-lizenzschluessel-0106">NA28 - SWORD Module</a>"#;
        let parsed_na28 = parse_unlock_info(na28);
        assert_eq!(
            parsed_na28.url.as_deref(),
            Some("https://www.die-bibel.de/en/shop/digitale-produkte/na28-app-lizenzschluessel-0106")
        );
        assert_eq!(
            parsed_na28.text,
            "Please visit the online store of the German Bible Society to purchase an unlock key."
        );

        let gerhfa = r#"********************\par * THIS MODULE IS LOCKED.  TO UNLOCK VISIT:\par * http://crosswire.org/sword/modules/registration/gerhfa2002.jsp\par ********************"#;
        let parsed_hfa = parse_unlock_info(gerhfa);
        assert_eq!(
            parsed_hfa.url.as_deref(),
            Some("http://crosswire.org/sword/modules/registration/gerhfa2002.jsp")
        );
        assert_eq!(parsed_hfa.text, "THIS MODULE IS LOCKED. TO UNLOCK VISIT.");
        assert!(!parsed_hfa.text.contains("****"));
        assert!(!parsed_hfa.text.contains("\\par"));
        assert!(!parsed_hfa.text.contains("http://"));

        let bare_only = "https://example.org/buy";
        let parsed_bare = parse_unlock_info(bare_only);
        assert_eq!(parsed_bare.url.as_deref(), Some("https://example.org/buy"));
        assert_eq!(parsed_bare.text, "");

        let unsafe_js = r#"Click <a href="javascript:alert(1)">here</a>"#;
        let parsed_js = parse_unlock_info(unsafe_js);
        assert_eq!(parsed_js.url, None);
        assert_eq!(parsed_js.text, "Click");
    }
}
