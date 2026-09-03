//! `PIDs/<platform>/<BV>/MWB_*` measured-value loader — an array of
//! [`DidDef`]. `MWB_BV_<bv>` is the base table; the detected variant's
//! `MWB_EV_<short>` is overlaid on it.

use std::collections::BTreeMap;

use crate::model::DidDef;

/// An indexed view of a single `MWB_*.json` file.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(from = "Vec<DidDef>")]
pub struct Mwb {
    pub dids: BTreeMap<u16, DidDef>,
}

impl From<Vec<DidDef>> for Mwb {
    fn from(dids: Vec<DidDef>) -> Self {
        Mwb {
            dids: dids.into_iter().map(|d| (d.did_u16(), d)).collect(),
        }
    }
}

impl Mwb {
    /// Combine two MWB tables — entries in `overlay` win over `self`.
    pub fn overlay(mut self, overlay: Mwb) -> Mwb {
        self.dids.extend(overlay.dids);
        self
    }
}
