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

use std::fs;
use std::path::Path;

use crate::decode::{decode, DecodeError};
use crate::model::Dtc;

#[derive(Debug, thiserror::Error)]
pub enum DtcError {
    #[error("I/O error reading {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("parse error in {path}: {source}")]
    Parse { path: String, source: DecodeError },
}

/// Parse a DTC table from an on-disk file (JSON or postcard).
pub fn load_dtc_file(path: &Path) -> Result<Vec<Dtc>, DtcError> {
    let display = path.display().to_string();
    let bytes = fs::read(path).map_err(|e| DtcError::Io {
        path: display.clone(),
        source: e,
    })?;
    parse_dtc_text(&bytes, &display)
}

/// Parse DTC bytes that were already read (e.g. from a ZIP archive).
/// `label` selects the format by extension (see [`crate::decode`]) and is
/// used for error messages.
pub fn parse_dtc_text(bytes: &[u8], label: &str) -> Result<Vec<Dtc>, DtcError> {
    decode(bytes, label).map_err(|source| DtcError::Parse {
        path: label.to_string(),
        source,
    })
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
