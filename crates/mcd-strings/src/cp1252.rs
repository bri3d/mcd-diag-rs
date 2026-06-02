//! Windows-1252 (cp1252) codec: the encoding of the `AStringData` pool and of
//! every ASCII ObjectID. Differs from Latin-1 only in `0x80..=0x9F`.

/// `0x80..=0x9F` to Unicode. Bytes undefined in cp1252 (`0x81 0x8D 0x8F 0x90
/// 0x9D`) keep their C1-control code point so the codec stays round-trippable.
const HIGH: [char; 32] = [
    '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}', '\u{017D}', '\u{008F}',
    '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
];

/// Decode a cp1252 byte slice to a `String` (every byte maps to one char).
pub fn decode(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| match b {
            0x80..=0x9F => HIGH[(b - 0x80) as usize],
            _ => char::from(b),
        })
        .collect()
}

/// Encode one `char` to its cp1252 byte. Characters with no cp1252
/// representation map to `?` (`0x3F`). ASCII ObjectIDs never hit that path.
pub fn encode_char(c: char) -> u8 {
    let cp = c as u32;
    if cp < 0x80 || (0xA0..=0xFF).contains(&cp) {
        return cp as u8;
    }
    match HIGH.iter().position(|&h| h == c) {
        Some(i) => 0x80 + i as u8,
        None => b'?',
    }
}
