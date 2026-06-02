//! Loader for the per-EV pattern files in `Patterns/<platform>/<BV>/PAT_*`.
//!
//! Each file describes one ECU Variant and lists the
//! `(odx_file_identifier, odx_file_version)` pairs it matches.  At runtime,
//! after we've read DID 0xF19E (ASAM/ODX File Identifier) and DID 0xF1A2
//! (ASAM/ODX File Version) from the ECU, we use these patterns to map the
//! response to a specific EV — and therefore to its `MWB_EV_*.json` /
//! `DTCDOP_VAGUDS_EV_*.json` data files.

use std::fs;
use std::path::Path;

use crate::decode::{decode, DecodeError, POSTCARD_EXT};
use crate::model::EcuVariantPattern;

#[derive(Debug, thiserror::Error)]
pub enum PatternError {
    #[error("I/O error reading {path}: {source}")]
    Io { path: String, source: std::io::Error },
    #[error("parse error in {path}: {source}")]
    Parse { path: String, source: DecodeError },
}

/// Read a single `PAT_EV_*` file from disk (JSON or postcard).
pub fn load_pattern_file(path: &Path) -> Result<EcuVariantPattern, PatternError> {
    let display = path.display().to_string();
    let bytes = fs::read(path).map_err(|e| PatternError::Io {
        path: display.clone(),
        source: e,
    })?;
    parse_pattern(&bytes, &display).map_err(|source| PatternError::Parse {
        path: display,
        source,
    })
}

/// Parse `PAT_*` bytes that were already read (e.g. from a ZIP).  `label`
/// selects the format by extension (see [`crate::decode`]).
pub fn parse_pattern(bytes: &[u8], label: &str) -> Result<EcuVariantPattern, DecodeError> {
    decode(bytes, label)
}

/// Walk a directory of `PAT_EV_*` files and return all pattern entries.
pub fn load_patterns_for_bv(bv_dir: &Path) -> Result<Vec<EcuVariantPattern>, PatternError> {
    let entries = fs::read_dir(bv_dir).map_err(|e| PatternError::Io {
        path: bv_dir.display().to_string(),
        source: e,
    })?;
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !matches!(p.extension().and_then(|s| s.to_str()), Some("json") | Some(POSTCARD_EXT)) {
            continue;
        }
        if !p
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.starts_with("PAT_"))
            .unwrap_or(false)
        {
            continue;
        }
        match load_pattern_file(&p) {
            Ok(pat) => out.push(pat),
            Err(e) => tracing::warn!("pattern parse error: {e}"),
        }
    }
    Ok(out)
}

/// Match a `(file_identifier, file_version)` pair (e.g. read from DIDs
/// 0xF19E + 0xF1A2) against a list of patterns.  Returns the first match.
pub fn match_variant<'a>(
    patterns: &'a [EcuVariantPattern],
    file_identifier: &str,
    file_version: &str,
) -> Option<&'a EcuVariantPattern> {
    for pat in patterns {
        for m in &pat.matching {
            if m.odx_file_identifier == file_identifier
                && (m.odx_file_version.is_empty()
                    || file_version.is_empty()
                    || m.odx_file_version == file_version)
            {
                return Some(pat);
            }
        }
    }
    // Fallback: identifier-only match (some ECUs report a different version).
    for pat in patterns {
        for m in &pat.matching {
            if m.odx_file_identifier == file_identifier {
                return Some(pat);
            }
        }
    }
    None
}
