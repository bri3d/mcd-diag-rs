//! DTC loader: parse a `DTCDOP_VAGUDS_EV_*` file into a list of [`Dtc`]
//! entries.  The file is a top-level array (JSON or postcard — see
//! [`crate::decode`]):
//!
//! ```jsonc
//! [
//!   {
//!     "trouble_code": 2669,
//!     "dtc": "P012300",
//!     "level": 2,
//!     "raw_description": "Throttle/Pedal Pos.Sensor A Circ. High Input",
//!     "translated_description": "<?xml ... </String>"
//!   }
//! ]
//! ```

use crate::decode::{self, SectionError};
use crate::model::Dtc;

/// Parse a DTC table. `label` selects the format by extension (see
/// [`crate::decode`]) and names the file in any error.
pub fn parse_dtc_text(bytes: &[u8], label: &str) -> Result<Vec<Dtc>, SectionError> {
    decode::parse(bytes, label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_dtc_table() {
        let src = br#"[
          { "trouble_code": 2669, "dtc": "P012300", "level": 2,
            "raw_description": "Throttle high", "translated_description": "Throttle high" },
          { "trouble_code": 2670, "dtc": "P012200", "level": 2,
            "raw_description": "Throttle low", "translated_description": "Throttle low" }
        ]"#;
        let dtcs = parse_dtc_text(src, "test").unwrap();
        assert_eq!(dtcs.len(), 2);
        assert_eq!(dtcs[0].trouble_code, 2669);
        assert_eq!(dtcs[0].dtc, "P012300");
        assert_eq!(dtcs[1].dtc, "P012200");
    }
}
