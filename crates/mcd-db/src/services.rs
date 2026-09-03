//! Semantic-tagged diagnostic services in `Services/<platform>/<bv>/SVC_<bv>`.
//!
//! See [`mcd_schema::ServicesFile`]. `mcd-extract` resolves each base
//! variant's layer stack (parents minus not-inherited diag-coms) and writes
//! what the ECU implements, request bytes included, ordered physical before
//! functional and widest DTC group first — so the first entry is the default.

pub use crate::model::{Addressing, DiagService, ServicesFile};

/// The MCD semantic for a fault-memory clear.
pub const FAULTCLEAR: &str = "FAULTCLEAR";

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
