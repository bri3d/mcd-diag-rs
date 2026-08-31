//! Shared loader for the `ADP_*` and `VRC_*` files.
//!
//! Both are a top-level array of [`crate::model::DidDef`]s — the same shape
//! as `MWB_*` — so callers read the record via UDS `0x22` and decode the
//! response with [`crate::codec::decode_structure_into`].  Files are JSON or
//! postcard; see [`crate::decode`].

use std::fs;
use std::path::Path;

use crate::decode::{decode, DecodeError};
use crate::model::DidDef;

#[derive(Debug, thiserror::Error)]
pub enum DidRecordError {
    #[error("I/O error reading {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("parse error in {path}: {source}")]
    Parse { path: String, source: DecodeError },
}

/// Load an `ADP_*` / `VRC_*` file into a list of [`DidDef`]s.
pub fn load_did_record_file(path: &Path) -> Result<Vec<DidDef>, DidRecordError> {
    let display = path.display().to_string();
    let bytes = fs::read(path).map_err(|e| DidRecordError::Io {
        path: display.clone(),
        source: e,
    })?;
    parse_did_records(&bytes, &display)
}

/// Parse an `ADP_*` / `VRC_*` document.  `label` selects the format by
/// extension (see [`crate::decode`]) and is used for error messages.
pub fn parse_did_records(bytes: &[u8], label: &str) -> Result<Vec<DidDef>, DidRecordError> {
    decode(bytes, label).map_err(|source| DidRecordError::Parse {
        path: label.to_string(),
        source,
    })
}
