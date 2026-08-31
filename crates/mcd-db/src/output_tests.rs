//! Output Tests — UDS Input/Output Control by Identifier (service `0x2F`,
//! "actuator test") catalog in `OutputTests/<platform>/<bv>/OT_<ev>.json`.
//!
//! Each file collapses the deep MCD schema into a self-contained per-EV
//! record:
//!
//! ```jsonc
//! {
//!   "ev_short_name": "EV_SoundActuaGen2AU64X_004",
//!   "long_name": "IO Control Actuator Test",
//!   "tests": [
//!     {
//!       "name": "Actuator for structure-borne sound",
//!       "did": 852,                              // 0x0354
//!       "long_name": "IO Control Data ...",
//!       "embeds_control_parameter": true,
//!       "control_data": { /* Structure — IO-control-data schema */ }
//!     }
//!   ]
//! }
//! ```
//!
//! Running a test is `2F <did> 03 <encoded control_data>`
//! (`shortTermAdjustment`); returning control to the ECU is `2F <did> 00`.
//!
//! The extractor decides [`OutputTest::embeds_control_parameter`] from the
//! object graph (`semantic: CONTROLPARAMETER-ID`): when `true` the encoded
//! `control_data` record already begins with the UDS `controlParameter`
//! byte, so the caller must NOT prepend its own `0x03`.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::decode::{decode, DecodeError, POSTCARD_EXT};
// The on-disk types live in the shared `mcd-schema` crate; re-exported so
// the historical `crate::output_tests::*` paths keep resolving.
pub use crate::model::{OutputTest, OutputTestsFile};

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("I/O error reading {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("parse error in {path}: {source}")]
    Parse { path: String, source: DecodeError },
}

/// Read a single `OT_<ev>` file from disk (JSON or postcard).
pub fn load_output_tests_file(path: &Path) -> Result<OutputTestsFile, LoadError> {
    let display = path.display().to_string();
    let bytes = fs::read(path).map_err(|e| LoadError::Io {
        path: display.clone(),
        source: e,
    })?;
    parse_output_tests(&bytes, &display)
}

/// Parse `OT_<ev>` bytes that were already read (e.g. from a ZIP).  `label`
/// selects the format by extension (see [`crate::decode`]).
pub fn parse_output_tests(bytes: &[u8], label: &str) -> Result<OutputTestsFile, LoadError> {
    decode(bytes, label).map_err(|source| LoadError::Parse {
        path: label.to_string(),
        source,
    })
}

/// All `OT_<ev>.json` files in `<mcd_root>/OutputTests/<platform>/<bv>/`,
/// keyed by EV short name (the JSON's `ev_short_name`, not the file stem).
pub fn load_output_tests_dir(dir: &Path) -> Result<BTreeMap<String, OutputTestsFile>, LoadError> {
    let entries = fs::read_dir(dir).map_err(|e| LoadError::Io {
        path: dir.display().to_string(),
        source: e,
    })?;
    let mut out = BTreeMap::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !matches!(
            p.extension().and_then(|s| s.to_str()),
            Some("json") | Some(POSTCARD_EXT)
        ) {
            continue;
        }
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if !stem.starts_with("OT_") {
            continue;
        }
        let file = load_output_tests_file(&p)?;
        out.insert(file.ev_short_name.clone(), file);
    }
    Ok(out)
}

/// Locate `OutputTests/<platform>/<bv>/` under the given MCD root.
pub fn output_tests_dir(mcd_root: &Path, platform: &str, bv: &str) -> std::path::PathBuf {
    mcd_root.join("OutputTests").join(platform).join(bv)
}
