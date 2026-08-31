//! Synthetic containers shared by the unit tests and `tests/container_parse.rs`.

/// 3-byte ALFID, no SDGs, separate `DRIVER` / `ERASE` / `DATA` blocks.
pub const LEGACY: &str = include_str!("../tests/fixtures/legacy.odx");

/// 2-byte ALFID, spec-version SDGs, `FLASH_DATA` blocks with a logical block
/// index.
pub const MODERN: &str = include_str!("../tests/fixtures/modern.odx");
