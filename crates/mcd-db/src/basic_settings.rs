//! Basic Settings — per-EV UDS routine catalog in
//! `BasicSettings/<platform>/<bv>/BS_<ev>.json`.
//!
//! Each file collapses the deep MCD schema into a self-contained per-EV
//! record:
//!
//! ```jsonc
//! {
//!   "ev_short_name": "EV_BrakeBoostBoschMQBOMG_005",
//!   "long_name": "Routine Control Basic Settings",
//!   "routines": [
//!     {
//!       "name": "Reset_of_State_Information",
//!       "rid": 870,                              // 0x366
//!       "long_name": "Routine ...",
//!       "request":  { /* Structure — option-record schema */ },
//!       "result":   { /* Structure — status payload schema */ }
//!     }
//!   ]
//! }
//! ```
//!
//! The `Structure` shape is the canonical [`crate::model::Structure`] so the
//! existing [`crate::codec::decode_structure_into`] decoder and
//! [`crate::encode::encode_option_record`] encoder work unchanged.

use crate::decode::{self, SectionError};
// The on-disk types live in the shared `mcd-schema` crate; re-exported so
// the historical `crate::basic_settings::*` paths keep resolving.
pub use crate::model::{BasicSettingsFile, Routine};

/// Parse `BS_<ev>` bytes that were already read. `label` selects the format
/// by extension (see [`crate::decode`]).
pub fn parse_basic_settings(bytes: &[u8], label: &str) -> Result<BasicSettingsFile, SectionError> {
    decode::parse(bytes, label)
}
