use serde::{Deserialize, Serialize};

use crate::{JsonValue, Structure};

/// One entry of a `FreezeFrame/FF_*` array — the layout of an
/// extended-data record returned by UDS `0x19 0x06`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct FreezeFrameRecord {
    /// Short human label like `"Standard Freeze Frame#1"`.
    pub name: String,
    pub description: Option<String>,
    /// Inclusive low end of the snapshot record-id range this schema covers.
    /// Usually an integer; the extractor occasionally emits a non-numeric
    /// string for a degenerate record — use [`FreezeFrameRecord::id_range`].
    pub lower_limit: JsonValue,
    /// Inclusive high end.  Equal to `lower_limit` for most entries.
    pub upper_limit: JsonValue,
    /// Bytes between the start of the UDS response and the structure payload.
    pub data_offset: u32,
    /// The record's structure.  The JSON key is `obj`.
    #[serde(rename = "obj")]
    pub structure: Structure,
}

impl FreezeFrameRecord {
    /// The `[lower, upper]` record-id range — `None` when either bound is a
    /// non-numeric string (such a record matches no numeric record id).
    pub fn id_range(&self) -> Option<(u32, u32)> {
        Some((
            ff_limit_u32(&self.lower_limit)?,
            ff_limit_u32(&self.upper_limit)?,
        ))
    }
}

/// Coerce a freeze-frame record-id bound (an integer, or a decimal string)
/// to `u32`; `None` for anything non-numeric or out of range.
fn ff_limit_u32(v: &serde_json::Value) -> Option<u32> {
    if let Some(n) = v.as_u64() {
        return u32::try_from(n).ok();
    }
    v.as_str()?.parse().ok()
}
