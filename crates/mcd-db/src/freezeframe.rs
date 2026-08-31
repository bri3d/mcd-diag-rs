//! Loader for `FF_EV_*` freeze-frame files.
//!
//! Each file is a top-level array of [`FreezeFrameRecord`]s (JSON or
//! postcard — see [`crate::decode`]); every entry describes the layout of an
//! extended-data record returned by UDS
//! `0x19 0x06` (ReportDTCExtDataRecordByDTCNumber).  An entry carries the
//! range of record-ids that select it and an inline `obj` structure.
//!
//! [`FreezeFrameCatalog::lookup`] picks the entry whose
//! `[lower_limit, upper_limit]` range covers a requested record id.

use std::fs;
use std::path::Path;

use crate::decode::{decode, DecodeError};
// Re-exported so the historical `crate::freezeframe::FreezeFrameRecord` path
// keeps resolving; the type itself lives in the shared `mcd-schema` crate.
pub use crate::model::FreezeFrameRecord;

#[derive(Debug, thiserror::Error)]
pub enum FreezeFrameError {
    #[error("I/O error reading {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("parse error in {path}: {source}")]
    Parse { path: String, source: DecodeError },
}

/// A freeze-frame schema catalog — the records of one `FF_*.json`, plus a
/// record-id range lookup.
#[derive(Debug, Clone, Default)]
pub struct FreezeFrameCatalog {
    pub records: Vec<FreezeFrameRecord>,
}

impl FreezeFrameCatalog {
    /// Find the schema whose `[lower, upper]` range covers `record_id`.
    /// Records with a non-numeric record-id bound never match.
    pub fn lookup(&self, record_id: u32) -> Option<&FreezeFrameRecord> {
        self.records
            .iter()
            .find(|r| matches!(r.id_range(), Some((lo, hi)) if record_id >= lo && record_id <= hi))
    }
}

/// Read a single `FF_EV_*` file (JSON or postcard).
pub fn load_freezeframe_file(path: &Path) -> Result<FreezeFrameCatalog, FreezeFrameError> {
    let display = path.display().to_string();
    let bytes = fs::read(path).map_err(|e| FreezeFrameError::Io {
        path: display.clone(),
        source: e,
    })?;
    parse_freezeframe(&bytes, &display).map_err(|source| FreezeFrameError::Parse {
        path: display,
        source,
    })
}

/// Parse `FF_*` bytes that were already read (e.g. from a ZIP archive).
/// `label` selects the format by extension (see [`crate::decode`]).
pub fn parse_freezeframe(bytes: &[u8], label: &str) -> Result<FreezeFrameCatalog, DecodeError> {
    let records: Vec<FreezeFrameRecord> = decode(bytes, label)?;
    Ok(FreezeFrameCatalog { records })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_two_record_ranges() {
        let src = br#"[
          {
            "name": "Standard DTC Information",
            "description": null,
            "lower_limit": 1, "upper_limit": 1, "data_offset": 1,
            "obj": {
              "type": "STRUCTURE", "long_name": "Standard DTC Information",
              "description": null, "byte_size": 1,
              "parameters": [
                { "type": "PARAMETER", "long_name": "DTC Priority",
                  "byte_position": 0, "bit_position": 0, "parameter_type": "VALUE",
                  "default_value": null,
                  "dop": { "type": "DOP", "coded_base_data_type": "A_UINT32",
                           "bit_length": 8, "endianness": "big",
                           "compu_category": "IDENTICAL" } }
              ]
            }
          },
          {
            "name": "Standard Freeze Frame#1",
            "description": null,
            "lower_limit": 2, "upper_limit": 2, "data_offset": 1,
            "obj": {
              "type": "STRUCTURE", "long_name": "Standard Freeze Frame#1",
              "description": null, "byte_size": 1, "parameters": []
            }
          }
        ]"#;
        let cat = parse_freezeframe(src, "FF_test.json").unwrap();
        assert_eq!(cat.records.len(), 2);
        assert_eq!(cat.lookup(1).unwrap().name, "Standard DTC Information");
        assert_eq!(cat.lookup(2).unwrap().name, "Standard Freeze Frame#1");
        assert!(cat.lookup(3).is_none());
    }
}
