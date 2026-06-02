use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum StringError {
    #[error("I/O error on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("string pool file not found in {dir}: {name} (.idx/.data, optionally .gz)")]
    NotFound { dir: PathBuf, name: String },
    #[error("malformed {kind} string database: {detail}")]
    Malformed { kind: &'static str, detail: String },
}

pub type Result<T> = std::result::Result<T, StringError>;
