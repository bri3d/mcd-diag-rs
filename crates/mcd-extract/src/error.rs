use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum ExtractError {
    #[error(transparent)]
    Pbl(#[from] mcd_pbl::PblError),
    #[error(transparent)]
    Strings(#[from] mcd_strings::StringError),
    #[error(transparent)]
    Object(#[from] mcd_objects::ObjError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("object not found: {pool}/{object}")]
    ObjectNotFound { pool: String, object: String },
    #[error("I/O error on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// A parse/consistency failure.
    #[error("{0}")]
    Parse(String),
    /// Bad run input — a missing directory, an unloadable translations file.
    #[error("{0}")]
    Input(String),
}

pub type Result<T> = std::result::Result<T, ExtractError>;

impl ExtractError {
    pub(crate) fn parse(msg: impl Into<String>) -> ExtractError {
        ExtractError::Parse(msg.into())
    }

    pub(crate) fn input(msg: impl Into<String>) -> ExtractError {
        ExtractError::Input(msg.into())
    }
}
