//! Diagnostic Object Properties: the leaf DOP, its COMPU-METHOD pieces, and
//! the `Dop` enum with its two wire mirrors.

use serde::{Deserialize, Serialize};

use crate::{displayed, Constraint, JsonValue, Limit, Structure};

/// A single entry inside `compu_scales`.  The dump uses two distinct
/// shapes here: TEXTTABLE entries have `lower_limit`/`upper_limit`/
/// `long_name`; LINEAR-piecewise entries have `coded_*`/`physical_*`/
/// `formula`.  All fields are optional so a single struct covers both.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CompuScale {
    #[serde(default)]
    pub lower_limit: JsonValue,
    #[serde(default)]
    pub upper_limit: JsonValue,
    pub long_name: Option<String>,
    pub long_name_id: Option<String>,
    /// `long_name_id` resolved through `TRANSLATEDTEXT.csv` at extract time —
    /// the label ODIS shows for this table entry.  `None` when the extract ran
    /// without a translations file, or the id has no row.
    pub translated_name: Option<String>,
    // LINEAR-piecewise fields:
    pub coded_lower_limit: Option<Limit>,
    pub coded_upper_limit: Option<Limit>,
    pub physical_lower_limit: Option<Limit>,
    pub physical_upper_limit: Option<Limit>,
    pub formula: Option<String>,
}

impl CompuScale {
    /// The label to show for this table entry: the ODIS translation when the
    /// extract resolved one, else the MCD engineering `long_name`.
    pub fn display_name(&self) -> Option<&str> {
        displayed(&self.translated_name, &self.long_name)
    }
}

/// Unit metadata attached to a leaf DOP.  The dump nests SI-exponent
/// information that we don't need at runtime — only `display_name` is
/// surfaced to the GUI.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct UnitInfo {
    pub long_name: Option<String>,
    pub long_name_id: Option<String>,
    /// `long_name_id` resolved through `TRANSLATEDTEXT.csv` at extract time.
    pub translated_name: Option<String>,
    pub description: Option<String>,
    pub display_name: Option<String>,
    pub factor_si_to_unit: Option<f64>,
    pub offset_si_to_unit: Option<f64>,
}

impl UnitInfo {
    /// Best display string for the GUI (`display_name` if available).
    pub fn label(&self) -> Option<&str> {
        self.display_name.as_deref().or(self.long_name.as_deref())
    }
}

/// The `compu_scale` of a `LINEAR` / `SCALE-LINEAR` DOP.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LinearScale {
    pub coded_lower_limit: Option<Limit>,
    pub coded_upper_limit: Option<Limit>,
    pub physical_lower_limit: Option<Limit>,
    pub physical_upper_limit: Option<Limit>,
    /// ASCII formula like `"(0.0 + (x * 0.03125)) / 1.0"`.
    pub formula: String,
}

// DOP: Diagnostic Object Property

/// A simple leaf DOP — describes how to decode a raw bit-field into a
/// physical value.
///
/// RESERVED parameters in the MCD dump have a minimal DOP that omits
/// most of these fields, so almost every field is `Option<...>` for
/// robustness.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct LeafDop {
    #[serde(default)]
    pub coded_base_data_type: String,
    #[serde(default)]
    pub diag_coded_type: String,
    /// Length in bits.  `None` for MIN-MAX-LENGTH-TYPE strings.
    pub bit_length: Option<u32>,
    /// Hex-encoded mask string (e.g. `"01"`).
    pub bit_mask: Option<String>,
    /// MIN-MAX-LENGTH-TYPE string bounds, in bytes.
    pub min_length: Option<u32>,
    pub max_length: Option<u32>,
    /// MIN-MAX-LENGTH-TYPE termination (`ZERO` / `HEX-FF` / `END-OF-PDU`).
    pub termination: Option<String>,
    pub encoding: Option<String>,
    pub endianness: Option<String>,
    #[serde(default)]
    pub physical_base_data_type: String,
    pub display_radix: Option<u8>,
    pub precision: Option<u8>,
    pub units: Option<UnitInfo>,
    pub internal_constraint: Option<Constraint>,
    pub physical_constraint: Option<Constraint>,
    pub calculation_type: Option<String>,
    #[serde(default)]
    pub compu_category: String,
    /// Present when `compu_category == "TEXTTABLE"`.
    #[serde(default)]
    pub compu_scales: Vec<CompuScale>,
    /// Present when `compu_category == "TEXTTABLE"` (fallback text).
    pub compu_default_value: Option<String>,
    /// Present when `compu_category == "LINEAR"` / `"SCALE-LINEAR"`.
    pub compu_scale: Option<LinearScale>,
    /// For `PARAM-LENGTH-INFO-TYPE` DOPs: the `short_name` of the sibling
    /// `LENGTH-KEY` parameter that supplies this parameter's byte length at
    /// encode time. The encoder uses this to auto-fill the LENGTH-KEY field
    /// from the encoded length of the value the user supplies.
    pub length_key_short_name: Option<String>,
}

impl LeafDop {
    /// Returns true when the DOP describes a textual (ASCII / Unicode) value.
    pub fn is_text(&self) -> bool {
        matches!(
            self.coded_base_data_type.as_str(),
            "A_ASCIISTRING" | "A_UTF8STRING" | "A_UNICODE2STRING"
        )
    }
    /// Big-endian flag (default `true` if unspecified or unknown).
    pub fn is_big_endian(&self) -> bool {
        !matches!(
            self.endianness.as_deref(),
            Some("little" | "LITTLE" | "LSB")
        )
    }
}

/// `dop` can be a leaf DOP, a nested STRUCTURE, an end-of-PDU repeating field,
/// a MUX, or one of the less-common DYNAMIC-LENGTH-FIELD / STATIC-FIELD shapes.
///
/// Serialised internally tagged (`{ "type": "DOP", … }`) in JSON, but
/// externally tagged in postcard — see the module docs.
#[derive(Debug, Clone)]
pub enum Dop {
    /// Boxed because `LeafDop` is by far the largest variant — keeping it
    /// inline would bloat every `Dop` (and every `Option<Dop>` on a
    /// `Parameter`) to its size.
    Leaf(Box<LeafDop>),
    Structure(Structure),
    EndOfPdu {
        structure: Box<Structure>,
        min_repeats: Option<u32>,
        max_repeats: Option<u32>,
    },
    Mux {
        byte_position: Option<u32>,
        switch_key: Box<LeafDop>,
        cases: Vec<MuxCase>,
        default_case: Option<Box<MuxCase>>,
    },
    /// `STATIC-FIELD` — a sequence of identical structures with a fixed
    /// element size and a fixed count.
    StaticField {
        basic_structure: Option<Box<Structure>>,
        structure: Option<Box<Structure>>,
        fixed_number_of_items: Option<u32>,
        item_byte_size: Option<u32>,
    },
    /// `DYNAMIC-LENGTH-FIELD` — a sequence of identical structures whose
    /// count is inferred from a length parameter elsewhere in the PDU.
    DynamicLengthField {
        basic_structure: Option<Box<Structure>>,
        structure: Option<Box<Structure>>,
        item_byte_size: Option<u32>,
    },
    /// `DYNAMIC-ENDMARKER-FIELD` — a sequence terminated by a sentinel byte
    /// pattern. Decoded as an end-of-PDU repetition; the terminator is ignored.
    DynamicEndmarkerField {
        basic_structure: Option<Box<Structure>>,
        structure: Option<Box<Structure>>,
        termination_value: Option<JsonValue>,
    },
}

// `#[serde(remote)]` mirrors of `Dop`: DopJson is for internal tags (JSON),
// DopPostcard is for external tags (Postcard)
#[allow(dead_code)]
#[derive(Serialize, Deserialize)]
#[serde(remote = "Dop", tag = "type")]
enum DopJson {
    #[serde(rename = "DOP")]
    Leaf(Box<LeafDop>),
    #[serde(rename = "STRUCTURE")]
    Structure(Structure),
    #[serde(rename = "END-OF-PDU-FIELD")]
    EndOfPdu {
        structure: Box<Structure>,
        min_repeats: Option<u32>,
        max_repeats: Option<u32>,
    },
    #[serde(rename = "MUX")]
    Mux {
        byte_position: Option<u32>,
        switch_key: Box<LeafDop>,
        #[serde(default)]
        cases: Vec<MuxCase>,
        default_case: Option<Box<MuxCase>>,
    },
    #[serde(rename = "STATIC-FIELD")]
    StaticField {
        basic_structure: Option<Box<Structure>>,
        structure: Option<Box<Structure>>,
        fixed_number_of_items: Option<u32>,
        item_byte_size: Option<u32>,
    },
    #[serde(rename = "DYNAMIC-LENGTH-FIELD")]
    DynamicLengthField {
        basic_structure: Option<Box<Structure>>,
        structure: Option<Box<Structure>>,
        item_byte_size: Option<u32>,
    },
    #[serde(rename = "DYNAMIC-ENDMARKER-FIELD")]
    DynamicEndmarkerField {
        basic_structure: Option<Box<Structure>>,
        structure: Option<Box<Structure>>,
        termination_value: Option<JsonValue>,
    },
}

#[allow(dead_code)]
#[derive(Serialize, Deserialize)]
#[serde(remote = "Dop")]
enum DopPostcard {
    Leaf(Box<LeafDop>),
    Structure(Structure),
    EndOfPdu {
        structure: Box<Structure>,
        min_repeats: Option<u32>,
        max_repeats: Option<u32>,
    },
    Mux {
        byte_position: Option<u32>,
        switch_key: Box<LeafDop>,
        cases: Vec<MuxCase>,
        default_case: Option<Box<MuxCase>>,
    },
    StaticField {
        basic_structure: Option<Box<Structure>>,
        structure: Option<Box<Structure>>,
        fixed_number_of_items: Option<u32>,
        item_byte_size: Option<u32>,
    },
    DynamicLengthField {
        basic_structure: Option<Box<Structure>>,
        structure: Option<Box<Structure>>,
        item_byte_size: Option<u32>,
    },
    DynamicEndmarkerField {
        basic_structure: Option<Box<Structure>>,
        structure: Option<Box<Structure>>,
        termination_value: Option<JsonValue>,
    },
}

impl Serialize for Dop {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if s.is_human_readable() {
            DopJson::serialize(self, s)
        } else {
            DopPostcard::serialize(self, s)
        }
    }
}

impl<'de> Deserialize<'de> for Dop {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if d.is_human_readable() {
            DopJson::deserialize(d)
        } else {
            DopPostcard::deserialize(d)
        }
    }
}

impl Dop {
    /// Underlying structure for STATIC-FIELD / DYNAMIC-LENGTH-FIELD / EOPF.
    pub fn child_structure(&self) -> Option<&Structure> {
        match self {
            Dop::Structure(s) => Some(s),
            Dop::EndOfPdu { structure, .. } => Some(structure),
            Dop::StaticField {
                basic_structure,
                structure,
                ..
            }
            | Dop::DynamicLengthField {
                basic_structure,
                structure,
                ..
            }
            | Dop::DynamicEndmarkerField {
                basic_structure,
                structure,
                ..
            } => structure.as_deref().or(basic_structure.as_deref()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MuxCase {
    pub short_name: Option<String>,
    pub long_name: Option<String>,
    pub lower_limit: Option<JsonValue>,
    pub upper_limit: Option<JsonValue>,
    pub structure: Option<Structure>,
}
