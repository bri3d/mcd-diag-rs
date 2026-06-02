//! Loader for `ADP_EV_*` adaptation files.
//!
//! Each file is a top-level array of [`crate::model::DidDef`]s — the same
//! shape as `MWB_*`.  Adaptations are read with UDS `0x22`
//! (ReadDataByIdentifier), the same path used by Measured Values, and the
//! response decodes through the existing
//! [`crate::codec::decode_structure_into`].

use std::path::Path;

use crate::did_records::load_did_record_file;
use crate::model::DidDef;

pub use crate::did_records::DidRecordError as AdaptError;

/// Read a single `ADP_EV_*` file (JSON or postcard).
pub fn load_adapts_file(path: &Path) -> Result<Vec<DidDef>, AdaptError> {
    load_did_record_file(path)
}

/// Parse `ADP_*` JSON bytes that were already read — mostly for tests.
pub fn parse_adapts(bytes: &[u8]) -> Result<Vec<DidDef>, AdaptError> {
    crate::did_records::parse_did_records(bytes, "ADP_test.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_one_real_adapt_entry() {
        let src = br#"[
          {
            "did": 3829,
            "long_name": "Recuperation",
            "long_name_id": "IDE08581",
            "description": null,
            "byte_position": null,
            "bit_position": 0,
            "structure": {
              "type": "STRUCTURE",
              "long_name": "Data Record: Calibration Data: Recuperation",
              "description": null,
              "byte_size": 1,
              "parameters": [
                { "type": "PARAMETER", "long_name": "Recuperation",
                  "byte_position": 0, "bit_position": 0, "parameter_type": "VALUE",
                  "default_value": null,
                  "dop": { "type": "DOP", "coded_base_data_type": "A_UINT32",
                           "diag_coded_type": "STANDARD-LENGTH-TYPE", "bit_length": 8,
                           "encoding": "NONE", "endianness": "big",
                           "physical_base_data_type": "A_UINT32",
                           "compu_category": "IDENTICAL" } }
              ]
            }
          }
        ]"#;
        let v = parse_adapts(src).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].did, 3829);
        assert_eq!(v[0].long_name.as_deref(), Some("Recuperation"));
        assert_eq!(v[0].structure.byte_size, Some(1));
        assert_eq!(v[0].structure.parameters.len(), 1);
    }
}
