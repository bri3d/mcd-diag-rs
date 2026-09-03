use serde::{Deserialize, Serialize};

use super::de_string_or_null;

/// One entry of a `DTCs/DTCDOP_*` array.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Dtc {
    /// The internal "trouble code" key used by MCD.
    pub trouble_code: u32,
    /// The 6-digit hex DTC string as displayed by VCDS / MCD, e.g.
    /// `"P012300"`.  Empty for the synthetic `0xFFFFFF` "All Supported DTCs"
    /// catch-all entry, which the extractor emits with a `null` code.
    #[serde(deserialize_with = "de_string_or_null")]
    pub dtc: String,
    pub level: u32,
    pub raw_description: Option<String>,
    pub translated_description: Option<String>,
}
