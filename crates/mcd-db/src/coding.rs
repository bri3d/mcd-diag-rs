//! Loader for `VRC_EV_*` coding files.
//!
//! VW Coding entries use the same shape as the adaptation catalog and as
//! `MWB_*` — a top-level array of [`crate::model::DidDef`]s — so they can be
//! read by UDS `0x22` and decoded by the shared codec.

use crate::decode::{self, SectionError};
use crate::model::DidDef;

/// Parse a `VRC_EV_*` document. Read through [`crate::index::BaseVariantIndex`]
/// at runtime; this is the shape check the tests below pin.
pub fn parse_coding(bytes: &[u8], label: &str) -> Result<Vec<DidDef>, SectionError> {
    decode::parse(bytes, label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_vw_coding_record() {
        let src = br#"[
          {
            "did": 1536,
            "long_name": "VW Coding Value",
            "long_name_id": "IDE00003",
            "description": null,
            "byte_position": null,
            "bit_position": 0,
            "structure": {
              "type": "STRUCTURE",
              "long_name": "VW Coding Value Textual",
              "description": null,
              "byte_size": 2,
              "parameters": [
                { "type": "PARAMETER", "long_name": "Vehicle_type",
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
        let v = parse_coding(src, "VRC_test.json").unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].did, 1536);
        assert_eq!(v[0].long_name.as_deref(), Some("VW Coding Value"));
        assert_eq!(
            v[0].structure.parameters[0].long_name.as_deref(),
            Some("Vehicle_type")
        );
    }
}
