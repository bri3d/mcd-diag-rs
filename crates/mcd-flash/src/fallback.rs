//! Default format identifiers for containers that declare no `ALFID`.
//!
//! Selected by ECU-variant short name. Only reachable below ECU-MEM spec
//! 3.0.0; at and above it a missing `ALFID` is an error.
//!
//! The checkMemory length-field width is not part of this table: it comes from
//! the width of the service's own length-key parameter, and the value from the
//! record it keys.

use crate::alfid::{Alfids, FormatId};
use crate::version::SpecVersion;

/// ECU-variant prefixes taking one-byte block addressing.
const BLOCK_ADDRESSED: &[&str] = &[
    "EV_ECM14L_",
    "EV_ECM14TFS",
    "EV_ECM14TSI",
    "EV_ECM18TSI",
    "EV_ECM18L",
    "EV_ECM20C7",
    "EV_ECM20STF",
    "EV_ECM20AVS",
    "EV_ECM20LAVS",
    "EV_ECM20TDI",
    "EV_ECM20LTDI",
    "EV_ECM20BTD01",
    "EV_ECM25MPI",
    "EV_ECM25TDI",
    "EV_ECM27LTDIA5",
    "EV_ECM27TDI",
    "EV_ECM30BIN",
    "EV_ECM30LTDIA5_A",
    "EV_ECM30QMP",
    "EV_ECM30TDI",
    "EV_ECM30TFS01",
    "EV_ECM30TNF",
    "EV_ECM30W36",
    "EV_ECM30TSI",
    "EV_ECM36FSI",
    "EV_ECM42FSI",
    "EV_ECM42HDZ",
    "EV_ECM42TDI",
    "EV_ECM142TDI",
    "EV_ECM242TDI",
    "EV_ECM40TFS",
    "EV_ECM63FSI",
    "EV_ECM68TMP",
];

/// Prefixes taking one-byte addressing except for one longer prefix that does
/// not: `(matched, excluded)`.
const BLOCK_ADDRESSED_EXCEPT: &[(&str, &str)] = &[
    ("EV_ECM18TFS", "EV_ECM18TFS021"),
    ("EV_ECM20TFS", "EV_ECM20TFS021"),
];

/// Prefixes taking four-byte addressing with an unaddressed checkMemory.
const WIDE_UNADDRESSED_CHECK: &[&str] = &["EV_Kombi", "BV_DashBoardUDS_"];

/// Prefixes taking four-byte addressing throughout.
const WIDE: &[&str] = &["EV_AirbaVW10BPAVW250"];

/// Format identifiers for `variant`, or `None` when no default applies and the
/// caller must treat the missing `ALFID` as fatal.
///
/// `declared` is the session's VW80126 version, which decides whether the
/// result's checkMemory formats are used.
pub fn alfids_for_variant(variant: &str, declared: SpecVersion) -> Option<Alfids> {
    let modern = declared >= SpecVersion::V2_0_0;
    let make = |erase: u8, download: u8, check: u8| {
        Some(Alfids {
            erase: FormatId::from_byte(erase),
            download: FormatId::from_byte(download),
            check: if modern {
                FormatId::default()
            } else {
                FormatId::from_byte(check)
            },
            effective_version: declared,
        })
    };

    if is_block_addressed(variant) {
        // Erase and checkMemory address one byte and carry no size;
        // RequestDownload announces a three-byte length.
        return make(0x01, 0x31, 0x01);
    }
    if WIDE_UNADDRESSED_CHECK
        .iter()
        .any(|p| variant.starts_with(p))
    {
        return make(0x44, 0x44, 0x04);
    }
    if WIDE.iter().any(|p| variant.starts_with(p)) {
        return make(0x44, 0x44, 0x44);
    }
    None
}

fn is_block_addressed(variant: &str) -> bool {
    BLOCK_ADDRESSED.iter().any(|p| variant.starts_with(p))
        || BLOCK_ADDRESSED_EXCEPT
            .iter()
            .any(|(p, except)| variant.starts_with(p) && !variant.starts_with(except))
        || matches_engine_pattern(variant)
}

/// Whole-string match of `[EG]V_ECM[0-9]{2}(TSI|TFS|FSI|MPI|TMP|TDI|SDI|BTD)[0-2]1`.
fn matches_engine_pattern(variant: &str) -> bool {
    const FAMILIES: &[&str] = &["TSI", "TFS", "FSI", "MPI", "TMP", "TDI", "SDI", "BTD"];

    let rest = match variant.strip_prefix("EV_ECM") {
        Some(rest) => rest,
        None => match variant.strip_prefix("GV_ECM") {
            Some(rest) => rest,
            None => return false,
        },
    };
    let bytes = rest.as_bytes();
    // Two digits, a three-letter family, then `[0-2]` and `1`.
    if bytes.len() != 7 || !bytes[..2].iter().all(u8::is_ascii_digit) {
        return false;
    }
    if !FAMILIES.contains(&&rest[2..5]) {
        return false;
    }
    matches!(bytes[5], b'0'..=b'2') && bytes[6] == b'1'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn erase_download_check(variant: &str) -> Option<(u8, u8, u8)> {
        alfids_for_variant(variant, SpecVersion::V1_2_0)
            .map(|a| (a.erase.to_byte(), a.download.to_byte(), a.check.to_byte()))
    }

    #[test]
    fn engine_variants_address_one_byte() {
        assert_eq!(
            erase_download_check("EV_ECM20TDI001234_001"),
            Some((0x01, 0x31, 0x01))
        );
        assert_eq!(
            erase_download_check("EV_ECM14L_0001"),
            Some((0x01, 0x31, 0x01))
        );
    }

    #[test]
    fn the_longer_exclusion_wins() {
        assert_eq!(
            erase_download_check("EV_ECM18TFS0001"),
            Some((0x01, 0x31, 0x01))
        );
        assert_eq!(erase_download_check("EV_ECM18TFS021xxx"), None);
        assert_eq!(erase_download_check("EV_ECM20TFS021xxx"), None);
    }

    #[test]
    fn the_engine_pattern_matches_whole_names_only() {
        assert!(matches_engine_pattern("EV_ECM99TSI01"));
        assert!(matches_engine_pattern("GV_ECM00BTD21"));
        // A trailing revision makes it no longer the whole string.
        assert!(!matches_engine_pattern("EV_ECM99TSI01_001"));
        // Family and final digits must both fit.
        assert!(!matches_engine_pattern("EV_ECM99XXX01"));
        assert!(!matches_engine_pattern("EV_ECM99TSI31"));
        assert!(!matches_engine_pattern("EV_ECM9TSI01"));
        // The pattern alone is enough, with no prefix in the lists.
        assert_eq!(
            erase_download_check("EV_ECM99SDI11"),
            Some((0x01, 0x31, 0x01))
        );
    }

    #[test]
    fn wide_addressing_groups() {
        assert_eq!(
            erase_download_check("EV_Kombi1234"),
            Some((0x44, 0x44, 0x04))
        );
        assert_eq!(
            erase_download_check("BV_DashBoardUDS_x"),
            Some((0x44, 0x44, 0x04))
        );
        assert_eq!(
            erase_download_check("EV_AirbaVW10BPAVW250_001"),
            Some((0x44, 0x44, 0x44))
        );
    }

    #[test]
    fn an_unknown_variant_has_no_default() {
        assert_eq!(erase_download_check("EV_SomethingElse"), None);
    }

    #[test]
    fn a_modern_session_zeroes_the_check_formats() {
        let a = alfids_for_variant("EV_AirbaVW10BPAVW250_001", SpecVersion::V2_0_0).unwrap();
        assert_eq!(a.check, FormatId::default());
        assert_eq!(a.erase.to_byte(), 0x44);
    }
}
