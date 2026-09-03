use serde::{Deserialize, Serialize};

use super::de_string_or_null;

/// A `Patterns/PAT_*` file — one ECU Variant and the
/// `(odx_file_identifier, odx_file_version)` pairs it matches.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EcuVariantPattern {
    /// Display name, e.g. `"ECM 00CSI 011 05E 907 309A"`.
    pub name: String,
    /// Short name, e.g. `"EV_ECM00CSI01105E907309A_001"` (the file stem).
    pub short_name: String,
    /// All patterns this EV matches.  The JSON key is `matching_patterns`.
    #[serde(rename = "matching_patterns", default)]
    pub matching: Vec<PatternMatch>,
    /// Free-form description, e.g. `@@ecu_type("...")`.
    pub description: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PatternMatch {
    /// ODX file identifier (DID `0xF19E`). Empty when the pattern matches on
    /// `subsystem_part_number` alone; an empty identifier never matches
    /// (`mcd_db::patterns::match_variant`).
    #[serde(deserialize_with = "de_string_or_null")]
    pub odx_file_identifier: String,
    /// ODX file version (DID `0xF1A2`).  Empty when the pattern places no
    /// version constraint — the extractor emits `null` in that case.
    #[serde(deserialize_with = "de_string_or_null")]
    pub odx_file_version: String,
    pub subsystem_part_number: Option<String>,
}
