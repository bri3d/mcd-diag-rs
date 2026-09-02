//! Loader for the per-EV pattern files in `Patterns/<platform>/<BV>/PAT_*`.
//!
//! Each file describes one ECU Variant and lists the
//! `(odx_file_identifier, odx_file_version)` pairs it matches.  At runtime,
//! after we've read DID 0xF19E (ASAM/ODX File Identifier) and DID 0xF1A2
//! (ASAM/ODX File Version) from the ECU, we use these patterns to map the
//! response to a specific EV — and therefore to its `MWB_EV_*.json` /
//! `DTCDOP_VAGUDS_EV_*.json` data files.

use crate::decode::{self, SectionError};
use crate::model::EcuVariantPattern;

/// Parse `PAT_*` bytes that were already read. `label` selects the format by
/// extension (see [`crate::decode`]).
pub fn parse_pattern(bytes: &[u8], label: &str) -> Result<EcuVariantPattern, SectionError> {
    decode::parse(bytes, label)
}

/// Match a `(file_identifier, file_version)` pair (e.g. read from DIDs
/// 0xF19E + 0xF1A2) against a list of patterns.  Returns the first match.
/// An empty identifier never matches — on either side. Some patterns carry
/// no `odx_file_identifier` at all (they key on `subsystem_part_number`,
/// which is not something we read off the ECU), and an ECU that fails to
/// answer DID `0xF19E` yields an empty identifier here. Comparing the two
/// with `==` would pair them off and confidently select an arbitrary EV, so
/// both are excluded before any comparison.
pub fn match_variant<'a>(
    patterns: &'a [EcuVariantPattern],
    file_identifier: &str,
    file_version: &str,
) -> Option<&'a EcuVariantPattern> {
    if file_identifier.is_empty() {
        return None;
    }
    let candidates = || {
        patterns.iter().flat_map(|pat| {
            pat.matching
                .iter()
                .filter(|m| !m.odx_file_identifier.is_empty())
                .map(move |m| (pat, m))
        })
    };
    for (pat, m) in candidates() {
        if m.odx_file_identifier == file_identifier
            && (m.odx_file_version.is_empty()
                || file_version.is_empty()
                || m.odx_file_version == file_version)
        {
            return Some(pat);
        }
    }
    // Fallback: identifier-only match (some ECUs report a different version).
    candidates()
        .find(|(_, m)| m.odx_file_identifier == file_identifier)
        .map(|(pat, _)| pat)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patterns() -> Vec<EcuVariantPattern> {
        serde_json::from_str(
            r#"[
              {
                "name": "part-number only",
                "short_name": "EV_PartNumberOnly",
                "matching_patterns": [
                  { "odx_file_identifier": null, "odx_file_version": null,
                    "subsystem_part_number": "DSNL1T-19J235-AA" }
                ],
                "description": null
              },
              {
                "name": "normal",
                "short_name": "EV_Normal",
                "matching_patterns": [
                  { "odx_file_identifier": "EV_ECM00", "odx_file_version": "001",
                    "subsystem_part_number": null }
                ],
                "description": null
              }
            ]"#,
        )
        .expect("a null odx_file_identifier must still parse")
    }

    #[test]
    fn null_identifier_patterns_parse() {
        let p = patterns();
        assert_eq!(p[0].matching[0].odx_file_identifier, "");
        assert_eq!(
            p[0].matching[0].subsystem_part_number.as_deref(),
            Some("DSNL1T-19J235-AA")
        );
    }

    /// The false match this guards: an ECU that answers nothing for 0xF19E
    /// must not be paired with a pattern that carries no identifier either.
    #[test]
    fn empty_identifiers_never_match() {
        let p = patterns();
        assert!(match_variant(&p, "", "").is_none());
        assert!(match_variant(&p, "", "001").is_none());
        // A real identifier still matches, and still falls back on version.
        assert_eq!(
            match_variant(&p, "EV_ECM00", "001").unwrap().short_name,
            "EV_Normal"
        );
        assert_eq!(
            match_variant(&p, "EV_ECM00", "999").unwrap().short_name,
            "EV_Normal"
        );
        assert!(match_variant(&p, "EV_Unknown", "001").is_none());
    }
}
