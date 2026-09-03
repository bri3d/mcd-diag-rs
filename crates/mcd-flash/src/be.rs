//! Big-endian integer packing, shared by the ALFID encoders, the request
//! builder and the response readers.

/// Truncating big-endian encode to exactly `width` bytes. Width zero yields
/// nothing — eraseMemory carries no length.
pub(crate) fn encode(value: u64, width: usize) -> Vec<u8> {
    let full = value.to_be_bytes();
    if width >= full.len() {
        let mut out = vec![0u8; width - full.len()];
        out.extend_from_slice(&full);
        out
    } else {
        full[full.len() - width..].to_vec()
    }
}

/// Big-endian decode; bytes beyond the low eight shift out.
pub(crate) fn decode(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0u64, |acc, b| (acc << 8) | *b as u64)
}
