use std::path::PathBuf;

/// Errors from opening pools, parsing the PBL index, or decompressing objects.
#[derive(Debug, thiserror::Error)]
pub enum PblError {
    #[error("I/O error on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("malformed PBL key file {path}: {reason}")]
    BadKeyFile { path: PathBuf, reason: String },
    #[error("PBL key length {0}, expected 4")]
    BadKeyLength(usize),
    #[error("PBL locator length {0}, expected 6, 8, or 12")]
    BadLocatorLength(usize),
    #[error("object locator [{pos}..+{len}] runs past .db end ({db_len} bytes)")]
    LocatorOutOfRange { pos: u64, len: u64, db_len: usize },
    #[error("zlib decompress failed for object at {pos}: {source}")]
    Decompress {
        pos: u64,
        #[source]
        source: std::io::Error,
    },
    #[error("object at {pos}: decompressed {got} bytes, locator says {expected}")]
    SizeMismatch {
        pos: u64,
        got: usize,
        expected: usize,
    },
}

pub type Result<T> = std::result::Result<T, PblError>;
