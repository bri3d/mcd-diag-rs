use serde::{Deserialize, Serialize};

use crate::{displayed, Structure};

/// One MWB / DID entry as it appears in `MWB_*` (and, with the same
/// shape, `ADP_*` / `VRC_*`).  The file is a top-level array.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DidDef {
    pub did: u32,
    pub long_name: Option<String>,
    pub long_name_id: Option<String>,
    /// `long_name_id` resolved through `TRANSLATEDTEXT.csv` at extract time —
    /// the record name ODIS shows.  Use [`DidDef::display_name`].
    pub translated_name: Option<String>,
    pub description: Option<String>,
    pub byte_position: Option<u32>,
    #[serde(default)]
    pub bit_position: u32,
    pub structure: Structure,
}

impl DidDef {
    /// The DID encoded as a UDS `0x22` data identifier (`u16`).
    pub fn did_u16(&self) -> u16 {
        self.did as u16
    }

    /// The name to show for this record: the ODIS translation of
    /// `long_name_id` when the extract resolved one, else the MCD engineering
    /// `long_name`.
    pub fn display_name(&self) -> Option<&str> {
        displayed(&self.translated_name, &self.long_name)
    }
}
