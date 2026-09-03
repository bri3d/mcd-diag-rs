use serde::{Deserialize, Serialize};

use crate::Structure;

/// Per-EV basic-settings catalog — the top-level shape of `BS_<ev>`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct BasicSettingsFile {
    /// EV short name, e.g. `"EV_BrakeBoostBoschMQBOMG_005"`.
    pub ev_short_name: String,
    /// Human label, copied from the table object's `long_name` when present.
    pub long_name: Option<String>,
    pub routines: Vec<Routine>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Routine {
    /// Routine map_key, e.g. `"Initialization_brake_booster"`.
    pub name: String,
    /// 16-bit UDS routine identifier (the high 16 bits are 0).
    pub rid: u32,
    /// Optional human label from the routine's STRUC `long_name`.
    pub long_name: Option<String>,
    /// Request payload schema for `0x31 0x01 <RID> <option_record>`.
    /// `None` when the routine takes no option record.
    pub request: Option<Structure>,
    /// Result payload schema for `0x31 0x03 <RID>`.
    /// `None` when there's no status record defined.
    pub result: Option<Structure>,
}
