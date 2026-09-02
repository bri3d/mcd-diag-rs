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

use crate::decode::{self, SectionError};
pub use crate::model::{Addressing, DiagService, ServicesFile};

/// The MCD semantic for a fault-memory clear.
pub const FAULTCLEAR: &str = "FAULTCLEAR";

/// Parse `SVC_<bv>` bytes already read. `label` selects the format by
/// extension (see [`crate::decode`]).
pub fn parse_services(bytes: &[u8], label: &str) -> Result<ServicesFile, SectionError> {
    decode::parse(bytes, label)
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
