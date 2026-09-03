//! MCD string storage: the `AStringData` (Windows-1252) and `UStringData`
//! (UTF-16LE) pools, plus the DJB2 hash used to key every string and ObjectID.
//!
//! [`StringStorage::load`] reads a project's pools; [`StringStorage::ascii`] /
//! [`StringStorage::unicode`] resolve the `u32` hashes stored inside objects,
//! and [`StringStorage::ascii_hash`] turns an ObjectID name into its PBL key.

pub mod cp1252;
mod error;
mod hash;
mod storage;
pub mod utf16le;

pub use error::{Result, StringError};
pub use hash::{djb2_ascii, djb2_unicode};
pub use storage::StringStorage;
