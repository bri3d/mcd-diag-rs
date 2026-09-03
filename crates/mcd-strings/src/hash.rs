//! The DJB2 string hash used to key every pooled string and every ObjectID.
//!
//! `h = h * 33 + c`, seed `5381`, masked to 31 bits with `0` remapped to `5`.
//! MCD hashes the ASCII pool over cp1252 *bytes* and the Unicode pool over
//! UTF-16 *code units*.

use crate::cp1252;

/// Masks to 31 bits and remaps `0` to `5`, as every pooled hash is.
pub(crate) fn finish(h: u32) -> u32 {
    let h = h & 0x7FFF_FFFF;
    if h == 0 {
        5
    } else {
        h
    }
}

/// DJB2 hash of an ASCII/cp1252 string (used for ObjectIDs and the `A` pool).
pub fn djb2_ascii(s: &str) -> u32 {
    let mut h: u32 = 5381;
    for c in s.chars() {
        h = h
            .wrapping_mul(33)
            .wrapping_add(cp1252::encode_char(c) as u32);
    }
    finish(h)
}

/// DJB2 hash of a string over its UTF-16 code units (the `U` pool).
pub fn djb2_unicode(s: &str) -> u32 {
    let mut h: u32 = 5381;
    for u in s.encode_utf16() {
        h = h.wrapping_mul(33).wrapping_add(u as u32);
    }
    finish(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_values() {
        // seed only, masked (nonzero) -> 5381
        assert_eq!(djb2_ascii(""), 5381);
        // 5381 * 33 + 0x61 == 177670
        assert_eq!(djb2_ascii("a"), 177670);
        assert_eq!(djb2_unicode(""), 5381);
        assert_eq!(djb2_unicode("a"), 177670);
    }
}
