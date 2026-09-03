//! UTF-16LE decoding, shared by the `U` string pool and native strings.

/// Decodes little-endian UTF-16 code units; a trailing odd byte is dropped.
pub fn decode(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    String::from_utf16_lossy(&units)
}
