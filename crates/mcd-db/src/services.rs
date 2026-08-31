//! Semantic-tagged diagnostic services in `Services/<platform>/<bv>/SVC_<bv>`.
//!
//! `mcd-extract` resolves each base variant's ODX layer stack — its parent
//! layers minus the diag-coms it declines to inherit — and writes what the
//! ECU implements, request bytes included:
//!
//! ```jsonc
//! {
//!   "bv_short_name": "BV_EnginContrModul1UDS",
//!   "services": [
//!     {
//!       "short_name": "DiagnServi_ClearResetEmissRelatDiagnInfor",
//!       "semantic": "FAULTCLEAR",
//!       "addressing": "Functional",
//!       "request_bytes": "04"
//!     }
//!   ]
//! }
//! ```
//!
//! Ordered by preference: physical before functional, widest DTC group first.
//! An emissions ECU does not inherit the generic `14 FF FF FF`, so the engine
//! controller's only clear is OBD mode `04`, functionally addressed.

use std::path::Path;

use crate::decode::{decode, DecodeError};
pub use crate::model::{Addressing, DiagService, ServicesFile};

/// The MCD semantic for a fault-memory clear.
pub const FAULTCLEAR: &str = "FAULTCLEAR";

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("I/O error reading {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("parse error in {path}: {source}")]
    Parse { path: String, source: DecodeError },
}

/// Read a single `SVC_<bv>` file from disk (JSON or postcard).
pub fn load_services_file(path: &Path) -> Result<ServicesFile, LoadError> {
    let display = path.display().to_string();
    let bytes = std::fs::read(path).map_err(|e| LoadError::Io {
        path: display.clone(),
        source: e,
    })?;
    parse_services(&bytes, &display)
}

/// Parse `SVC_<bv>` bytes already read (e.g. from a ZIP). `label` selects the
/// format by extension (see [`crate::decode`]).
pub fn parse_services(bytes: &[u8], label: &str) -> Result<ServicesFile, LoadError> {
    decode(bytes, label).map_err(|source| LoadError::Parse {
        path: label.to_string(),
        source,
    })
}

/// One ready-to-send fault clear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClearRequest {
    /// Name to show in the UI / log.
    pub label: String,
    /// The complete UDS request, service id included.
    pub request: Vec<u8>,
    pub addressing: Addressing,
}

impl ClearRequest {
    pub fn is_functional(&self) -> bool {
        self.addressing == Addressing::Functional
    }
}

/// Every fault clear this base variant implements, most-preferred first.
/// Services with no derivable request are skipped.
pub fn clear_requests(file: &ServicesFile) -> Vec<ClearRequest> {
    file.by_semantic(FAULTCLEAR)
        .filter_map(|s| {
            Some(ClearRequest {
                label: s.display_name().to_string(),
                request: s.request_bytes.clone()?,
                addressing: s.addressing,
            })
        })
        .collect()
}

/// Locate `Services/<platform>/<bv>/` under the given MCD root.
pub fn services_dir(mcd_root: &Path, platform: &str, bv: &str) -> std::path::PathBuf {
    mcd_root.join("Services").join(platform).join(bv)
}
