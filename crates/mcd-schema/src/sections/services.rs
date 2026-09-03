use serde::{Deserialize, Serialize};

use crate::hex::hex_bytes;
use crate::{displayed, Structure};

/// A service's `CP_RequestAddrMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Addressing {
    /// Sent to the ECU's own request id.
    #[default]
    Physical,
    /// Sent to [`CanAddresses::func_tx`]; every module implementing the
    /// service acts on it.
    Functional,
}

/// One diagnostic service a base variant implements, resolved through its
/// layer stack (`parent_layers_vector` minus each parent's
/// not-inherited-diag-coms list).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DiagService {
    /// MCD service short name, e.g. `"DiagnServi_ClearDiagnInfor"`.
    pub short_name: String,
    pub long_name: Option<String>,
    pub long_name_id: Option<String>,
    pub translated_name: Option<String>,
    /// MCD semantic tag — `"FAULTCLEAR"`, `"FAULTREAD"`, …
    pub semantic: String,
    #[serde(default)]
    pub addressing: Addressing,
    /// Pool id of the layer that supplied the service, for provenance.
    pub source_layer: String,
    /// The request's parameter list.
    pub request: Option<Structure>,
    /// The positive response's parameter list — the layout to decode a reply
    /// with. Absent when the service declares no positive response.
    pub pos_response: Option<Structure>,
    /// The request encoded from its database constants and defaults.
    /// `None` when a parameter needs a caller-supplied value.
    #[serde(default, with = "hex_bytes")]
    pub request_bytes: Option<Vec<u8>>,
}

impl DiagService {
    /// ODIS translation, else the MCD long name, else the short name.
    pub fn display_name(&self) -> &str {
        displayed(&self.translated_name, &self.long_name).unwrap_or(&self.short_name)
    }
}

/// Per-base-variant service catalog — the shape of `Services/…/SVC_<bv>`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ServicesFile {
    pub bv_short_name: String,
    pub services: Vec<DiagService>,
}

impl ServicesFile {
    /// Every service carrying `semantic`, in resolution order.
    pub fn by_semantic<'a>(&'a self, semantic: &'a str) -> impl Iterator<Item = &'a DiagService> {
        self.services.iter().filter(move |s| s.semantic == semantic)
    }
}
