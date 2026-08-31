//! Basic Settings — per-EV UDS routine catalog in
//! `BasicSettings/<platform>/<bv>/BS_<ev>.json`.
//!
//! Each file collapses the deep MCD schema into a self-contained per-EV
//! record:
//!
//! ```jsonc
//! {
//!   "ev_short_name": "EV_BrakeBoostBoschMQBOMG_005",
//!   "long_name": "Routine Control Basic Settings",
//!   "routines": [
//!     {
//!       "name": "Reset_of_State_Information",
//!       "rid": 870,                              // 0x366
//!       "long_name": "Routine ...",
//!       "request":  { /* Structure — option-record schema */ },
//!       "result":   { /* Structure — status payload schema */ }
//!     }
//!   ]
//! }
//! ```
//!
//! The `Structure` shape is the canonical [`crate::model::Structure`] so the
//! existing [`crate::codec::decode_structure_into`] decoder and
//! [`crate::encode::encode_option_record`] encoder work unchanged.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::decode::{decode, DecodeError, POSTCARD_EXT};
// The on-disk types live in the shared `mcd-schema` crate; re-exported so
// the historical `crate::basic_settings::*` paths keep resolving.
pub use crate::model::{BasicSettingsFile, Routine};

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

/// Read a single `BS_<ev>` file from disk (JSON or postcard).
pub fn load_basic_settings_file(path: &Path) -> Result<BasicSettingsFile, LoadError> {
    let display = path.display().to_string();
    let bytes = fs::read(path).map_err(|e| LoadError::Io {
        path: display.clone(),
        source: e,
    })?;
    parse_basic_settings(&bytes, &display)
}

/// Parse `BS_<ev>` bytes that were already read (e.g. from a ZIP).  `label`
/// selects the format by extension (see [`crate::decode`]).
pub fn parse_basic_settings(bytes: &[u8], label: &str) -> Result<BasicSettingsFile, LoadError> {
    decode(bytes, label).map_err(|source| LoadError::Parse {
        path: label.to_string(),
        source,
    })
}

/// All `BS_<ev>.json` files in `<mcd_root>/BasicSettings/<platform>/<bv>/`,
/// keyed by EV short name (the JSON's `ev_short_name`, not the file stem).
pub fn load_basic_settings_dir(
    dir: &Path,
) -> Result<BTreeMap<String, BasicSettingsFile>, LoadError> {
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
        if !stem.starts_with("BS_") {
            continue;
        }
        let file = load_basic_settings_file(&p)?;
        out.insert(file.ev_short_name.clone(), file);
    }
    Ok(out)
}

/// Locate `BasicSettings/<platform>/<bv>/` under the given MCD root.
pub fn basic_settings_dir(mcd_root: &Path, platform: &str, bv: &str) -> std::path::PathBuf {
    mcd_root.join("BasicSettings").join(platform).join(bv)
}
