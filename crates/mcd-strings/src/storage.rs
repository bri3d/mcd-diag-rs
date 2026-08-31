//! Loading the two MCD string pools (`AStringData`, `UStringData`).
//!
//! Each pool is an `.idx` + `.data` pair, optionally gzip-framed (`.gz`):
//!  * `.idx`  — `u32` count, then `count` × `(data_offset: u32, hash: u32)`.
//!  * `.data` — at each `data_offset`: `u32` char count, then the characters
//!    (cp1252, 1 byte each, for `A`; UTF-16LE, 2 bytes each, for `U`).

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

use flate2::read::GzDecoder;

use crate::cp1252;
use crate::error::{Result, StringError};
use crate::hash::djb2_ascii;

/// The resolved ASCII and Unicode string tables for one project.
pub struct StringStorage {
    ascii: HashMap<u32, String>,
    unicode: HashMap<u32, String>,
}

impl StringStorage {
    /// Load `A`/`UStringData.{idx,data}` (or their `.gz` forms) from `dir`.
    pub fn load(dir: &Path) -> Result<StringStorage> {
        let ascii = parse_tdb(
            &read_maybe_gz(dir, "AStringData.idx")?,
            &read_maybe_gz(dir, "AStringData.data")?,
            false,
        )?;
        let unicode = parse_tdb(
            &read_maybe_gz(dir, "UStringData.idx")?,
            &read_maybe_gz(dir, "UStringData.data")?,
            true,
        )?;
        Ok(StringStorage { ascii, unicode })
    }

    /// An empty storage — useful for tests and for objects that carry no
    /// pooled strings.
    pub fn empty() -> StringStorage {
        StringStorage {
            ascii: HashMap::new(),
            unicode: HashMap::new(),
        }
    }

    pub fn ascii(&self, hash: u32) -> Option<&str> {
        self.ascii.get(&hash).map(String::as_str)
    }

    pub fn unicode(&self, hash: u32) -> Option<&str> {
        self.unicode.get(&hash).map(String::as_str)
    }

    /// Look a hash up in the ASCII table first, then the Unicode table.
    pub fn get(&self, hash: u32) -> Option<&str> {
        self.ascii(hash).or_else(|| self.unicode(hash))
    }

    pub fn ascii_len(&self) -> usize {
        self.ascii.len()
    }

    pub fn unicode_len(&self) -> usize {
        self.unicode.len()
    }

    /// Resolve an ASCII ObjectID name to the `u32` key it occupies in a PBL
    /// `.key` file, replaying the `+11` collision probe used when the pool was
    /// built. If `name` is not pooled, its canonical DJB2 hash is returned.
    pub fn ascii_hash(&self, name: &str) -> u32 {
        let mut h = djb2_ascii(name);
        loop {
            match self.ascii.get(&h) {
                None => return h,
                Some(s) if s == name => return h,
                Some(_) => {
                    h = h.wrapping_add(11) & 0x7FFF_FFFF;
                    if h == 0 {
                        h = 5;
                    }
                }
            }
        }
    }
}

fn read_maybe_gz(dir: &Path, name: &str) -> Result<Vec<u8>> {
    let plain = dir.join(name);
    if plain.is_file() {
        return std::fs::read(&plain).map_err(|e| StringError::Io {
            path: plain,
            source: e,
        });
    }
    let gz = dir.join(format!("{name}.gz"));
    if gz.is_file() {
        let raw = std::fs::read(&gz).map_err(|e| StringError::Io {
            path: gz.clone(),
            source: e,
        })?;
        let mut out = Vec::new();
        GzDecoder::new(&raw[..])
            .read_to_end(&mut out)
            .map_err(|e| StringError::Io {
                path: gz,
                source: e,
            })?;
        return Ok(out);
    }
    Err(StringError::NotFound {
        dir: dir.to_path_buf(),
        name: name.to_string(),
    })
}

fn rd_u32(buf: &[u8], off: usize, kind: &'static str) -> Result<u32> {
    buf.get(off..off + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| StringError::Malformed {
            kind,
            detail: format!("truncated reading u32 at offset {off} (len {})", buf.len()),
        })
}

fn parse_tdb(idx: &[u8], data: &[u8], unicode: bool) -> Result<HashMap<u32, String>> {
    let kind = if unicode { "Unicode" } else { "ASCII" };
    let count = rd_u32(idx, 0, kind)? as usize;
    let mut map = HashMap::with_capacity(count);

    for i in 0..count {
        let rec = 4 + i * 8;
        let offset = rd_u32(idx, rec, kind)? as usize;
        let hash = rd_u32(idx, rec + 4, kind)?;
        let char_count = rd_u32(data, offset, kind)? as usize;
        let body = offset + 4;
        let byte_len = if unicode { char_count * 2 } else { char_count };

        let chars = data
            .get(body..body + byte_len)
            .ok_or_else(|| StringError::Malformed {
                kind,
                detail: format!(
                    "string at offset {offset} ({char_count} chars) runs past .data end"
                ),
            })?;
        let s = if unicode {
            let units: Vec<u16> = chars
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&units)
        } else {
            cp1252::decode(chars)
        };
        map.insert(hash, s);
    }
    Ok(map)
}
