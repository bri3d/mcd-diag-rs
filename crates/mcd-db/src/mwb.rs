//! Loader for the `MWB_*` (Measured Value Block) files in
//! `MCD_Data_Output/PIDs/<platform>/<BV>/`.
//!
//! Each file is a top-level array of [`DidDef`]s (JSON or postcard — see
//! [`crate::decode`]).  Two file naming conventions exist in each BV
//! directory:
//!
//! * `MWB_BV_<bv_name>` — Base-Variant DIDs (apply to every EV).
//! * `MWB_EV_<short_name>` — ECU-Variant DIDs (override / extend the BV).
//!
//! A typical loader workflow:
//!
//! 1. Load the BV file to populate the baseline DID table.
//! 2. After detecting the ECU variant on the bus (via DID 0xF19E / 0xF1A2),
//!    load the matching EV file and overlay it on top of the BV.

use std::collections::BTreeMap;

use crate::decode::{self, SectionError};
use crate::model::DidDef;

/// An indexed view of a single `MWB_*.json` file.
#[derive(Debug, Clone, Default)]
pub struct Mwb {
    pub source_path: String,
    pub dids: BTreeMap<u16, DidDef>,
}

impl Mwb {
    /// Combine two MWB tables — entries in `overlay` win over `self`.
    pub fn overlay(mut self, overlay: Mwb) -> Mwb {
        // `BTreeMap::extend` overwrites existing keys, so `overlay` wins.
        self.dids.extend(overlay.dids);
        self.source_path = format!("{} + {}", self.source_path, overlay.source_path);
        self
    }
}

/// Parse `MWB_*` bytes that were already read (e.g. from a ZIP archive).
/// `label` selects the format by extension (see [`crate::decode`]) and is
/// used for error messages and `Mwb::source_path`.
pub fn parse_mwb(bytes: &[u8], label: &str) -> Result<Mwb, SectionError> {
    let dids: Vec<DidDef> = decode::parse(bytes, label)?;
    let mut map = BTreeMap::new();
    for d in dids {
        map.insert(d.did_u16(), d);
    }
    Ok(Mwb {
        source_path: label.to_string(),
        dids: map,
    })
}
