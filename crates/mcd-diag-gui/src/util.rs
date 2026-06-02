//! Small shared helpers.

/// Render bytes as space-separated uppercase hex (`"DE AD BE EF"`).
pub fn hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}
