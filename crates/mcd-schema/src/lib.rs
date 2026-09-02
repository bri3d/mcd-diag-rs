//! The output schema for MCD diagnostic data — the single source of truth
//! for the contract between the `mcd-extract` producer and the
//! `mcd-db` consumer.
//!
//! * [`DidDef`] — one entry of a `PIDs/MWB_*` / `Adapts/ADP_*` /
//!   `Coding/VRC_*` array; owns a recursive [`Structure`] → [`Parameter`]
//!   → [`Dop`] tree.
//! * [`Dtc`] — one entry of a `DTCs/DTCDOP_*` array.
//! * [`EcuVariantPattern`] — a `Patterns/PAT_*` file.
//! * [`FreezeFrameRecord`] — one entry of a `FreezeFrame/FF_*` array.
//! * [`BasicSettingsFile`] / [`OutputTestsFile`] — a `BS_*` / `OT_*`.
//! * [`RoutingTable`] — a `Routing/<platform>/routing.json`.
//!
//! ## Two on-disk formats
//!
//! These types serialise to **two** wire formats from one definition:
//!
//! * **JSON** — what `mcd-extract` writes, for humans and third-party
//!   consumers.  The shape is exactly what it has always been.
//! * **postcard** — a compact binary form the diagnostics GUI reads at
//!   runtime (built by `pack-data`), for smaller archives and faster loads.
//!
//! postcard is *not self-describing*, so it cannot round-trip an internally
//! tagged enum or an arbitrary `serde_json::Value`.  Three spots therefore
//! carry format-aware `Serialize`/`Deserialize` impls that branch on
//! `Serializer`/`Deserializer` `is_human_readable()`: the [`JsonValue`]
//! newtype, and the [`Dop`] / [`Limit`] enums.  JSON output is byte-identical
//! either way — only the binary path differs.

use std::ops::{Deref, DerefMut};

use serde::{Deserialize, Serialize};

/// The one mapping from a section file's `(directory, file stem)` to the
/// schema type it must deserialise into.
///
/// `mcd-extract`'s write-time check and `pack-data`'s transcode both go
/// through this, so the producer and the consumer cannot disagree about what
/// a file is. `$with` is invoked as `$with!(Type)` for a recognised file;
/// `$fallback` is the expression for anything else.
#[macro_export]
macro_rules! dispatch_section {
    ($section:expr, $stem:expr, $with:ident, $fallback:expr) => {
        match ($section, $stem) {
            ("PIDs", s) if s.starts_with("MWB_") => $with!(::std::vec::Vec<$crate::DidDef>),
            ("Adapts", s) if s.starts_with("ADP_") => $with!(::std::vec::Vec<$crate::DidDef>),
            ("Coding", s) if s.starts_with("VRC_") => $with!(::std::vec::Vec<$crate::DidDef>),
            ("DTCs", s) if s.starts_with("DTCDOP_") => $with!(::std::vec::Vec<$crate::Dtc>),
            ("FreezeFrame", s) if s.starts_with("FF_") => {
                $with!(::std::vec::Vec<$crate::FreezeFrameRecord>)
            }
            ("Patterns", s) if s.starts_with("PAT_") => $with!($crate::EcuVariantPattern),
            ("BasicSettings", s) if s.starts_with("BS_") => $with!($crate::BasicSettingsFile),
            ("OutputTests", s) if s.starts_with("OT_") => $with!($crate::OutputTestsFile),
            ("Services", s) if s.starts_with("SVC_") => $with!($crate::ServicesFile),
            ("Routing", "routing") => $with!($crate::RoutingTable),
            _ => $fallback,
        }
    };
}

// Embedded JSON values

/// A free-form JSON value embedded in the schema (a scalar limit, a
/// `{ data_type, value }` wrapper, …).
///
/// Serialized to text in Postcard, kept as raw JSON in JSON.

#[derive(Debug, Clone, PartialEq, Default)]
pub struct JsonValue(pub serde_json::Value);

impl JsonValue {
    /// Consume the wrapper, returning the inner value.
    pub fn into_inner(self) -> serde_json::Value {
        self.0
    }
}

impl Deref for JsonValue {
    type Target = serde_json::Value;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for JsonValue {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl From<serde_json::Value> for JsonValue {
    fn from(v: serde_json::Value) -> Self {
        JsonValue(v)
    }
}

impl From<JsonValue> for serde_json::Value {
    fn from(v: JsonValue) -> Self {
        v.0
    }
}

impl Serialize for JsonValue {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if s.is_human_readable() {
            self.0.serialize(s)
        } else {
            // postcard et al.: store the compact JSON text — a self-contained
            // representation a non-self-describing format can round-trip.
            s.serialize_str(&self.0.to_string())
        }
    }
}

impl<'de> Deserialize<'de> for JsonValue {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if d.is_human_readable() {
            serde_json::Value::deserialize(d).map(JsonValue)
        } else {
            let text = String::deserialize(d)?;
            serde_json::from_str(&text)
                .map(JsonValue)
                .map_err(serde::de::Error::custom)
        }
    }
}

// Constraints and Limits

/// One end of an `internal_constraint` / `physical_constraint`, or of a
/// piecewise `compu_scale`.
///
/// Serialised internally tagged (`{ "type": "CLOSED", … }`) in JSON, but
/// externally tagged in postcard; see the module docs.
#[derive(Debug, Clone)]
pub enum Limit {
    /// A finite, inclusive endpoint.
    Closed { value: JsonValue },
    /// An unbounded endpoint.  `value` is always `null` in this case.
    Infinite,
    /// Catch-all for any other endpoint kind the MCD dump may emit
    /// (`OPEN` / `GT` / `GE` / `LT` / `LE`).
    Other,
}

impl Limit {
    /// If the limit is `CLOSED` with a numeric value, return it as `f64`.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Limit::Closed { value } => value.as_f64().or_else(|| value.as_i64().map(|v| v as f64)),
            _ => None,
        }
    }
}

// `Limit` has one wire shape in JSON and another in Postcard; in Postcard the
// enum is externally tagged rather than internally tagged.
#[allow(dead_code)]
#[derive(Serialize, Deserialize)]
#[serde(remote = "Limit", tag = "type", rename_all = "SCREAMING-KEBAB-CASE")]
enum LimitJson {
    Closed {
        value: JsonValue,
    },
    Infinite,
    #[serde(other)]
    Other,
}

#[allow(dead_code)]
#[derive(Serialize, Deserialize)]
#[serde(remote = "Limit")]
enum LimitPostcard {
    Closed { value: JsonValue },
    Infinite,
    Other,
}

impl Serialize for Limit {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if s.is_human_readable() {
            LimitJson::serialize(self, s)
        } else {
            LimitPostcard::serialize(self, s)
        }
    }
}

impl<'de> Deserialize<'de> for Limit {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if d.is_human_readable() {
            LimitJson::deserialize(d)
        } else {
            LimitPostcard::deserialize(d)
        }
    }
}

/// The name to show for a translated MCD object: the ODIS translation when
/// the extract resolved one, else the engineering `long_name`.
fn displayed<'a>(translated: &'a Option<String>, long: &'a Option<String>) -> Option<&'a str> {
    translated
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(long.as_deref())
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ScaleConstraint {
    pub lower_limit: Limit,
    pub upper_limit: Limit,
    pub validity: Option<String>,
    pub short_label: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Constraint {
    pub lower_limit: Option<Limit>,
    pub upper_limit: Option<Limit>,
    #[serde(default)]
    pub scale_constraints: Vec<ScaleConstraint>,
}

// COMPU-METHOD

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
    #[serde(default)]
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
    #[serde(default)]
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
    #[serde(default)]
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
    #[serde(default)]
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
    /// pattern.  Decoded as an end-of-PDU repetition for now.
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
        #[serde(default)]
        min_repeats: Option<u32>,
        #[serde(default)]
        max_repeats: Option<u32>,
    },
    #[serde(rename = "MUX")]
    Mux {
        byte_position: Option<u32>,
        switch_key: Box<LeafDop>,
        #[serde(default)]
        cases: Vec<MuxCase>,
        #[serde(default)]
        default_case: Option<Box<MuxCase>>,
    },
    #[serde(rename = "STATIC-FIELD")]
    StaticField {
        #[serde(default)]
        basic_structure: Option<Box<Structure>>,
        #[serde(default)]
        structure: Option<Box<Structure>>,
        #[serde(default)]
        fixed_number_of_items: Option<u32>,
        #[serde(default)]
        item_byte_size: Option<u32>,
    },
    #[serde(rename = "DYNAMIC-LENGTH-FIELD")]
    DynamicLengthField {
        #[serde(default)]
        basic_structure: Option<Box<Structure>>,
        #[serde(default)]
        structure: Option<Box<Structure>>,
        #[serde(default)]
        item_byte_size: Option<u32>,
    },
    #[serde(rename = "DYNAMIC-ENDMARKER-FIELD")]
    DynamicEndmarkerField {
        #[serde(default)]
        basic_structure: Option<Box<Structure>>,
        #[serde(default)]
        structure: Option<Box<Structure>>,
        #[serde(default)]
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

// Parameter and Structure types

/// One member of a [`Structure`].
///
/// The extractor distinguishes parameter kinds via `parameter_type`:
/// * `VALUE` — editable; an optional `default_value` seeds the field.
/// * `RESERVED` — fixed padding; carries a `default_value`.
/// * `CODED-CONST` / `PHYS-CONST` — fixed; the value is in `constant`.
/// * `SYSTEM` — a tester-supplied system parameter named by `sysparam`.
/// * `MATCHING-REQUEST-PARAM` — response only: a slice of the request echoed
///   back, located by `request_byte_position` and `byte_length`. No DOP.
///
/// Both `default_value` and `constant` are `{ "data_type", "value" }`
/// wrapper objects (or `null`) — use [`Parameter::default_scalar`] /
/// [`Parameter::const_scalar`] / [`Parameter::fixed_or_default`] to reach
/// the inner scalar.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Parameter {
    pub long_name: Option<String>,
    pub long_name_id: Option<String>,
    /// `long_name_id` resolved through `TRANSLATEDTEXT.csv` at extract time —
    /// the name ODIS shows for this parameter, where the MCD `long_name` is
    /// the engineering identifier.  Use [`Parameter::display_name`].
    #[serde(default)]
    pub translated_name: Option<String>,
    pub description: Option<String>,
    /// MCD parameter `short_name` (`Param_…`). Needed for LENGTH-KEY pairing:
    /// a `PARAM-LENGTH-INFO-TYPE` DOP's `length_key_short_name` references
    /// the LENGTH-KEY parameter by this name.
    #[serde(default)]
    pub short_name: Option<String>,
    pub byte_position: Option<u32>,
    #[serde(default)]
    pub bit_position: u32,
    pub parameter_type: Option<String>,
    /// `{ data_type, value }` wrapper for `VALUE` / `RESERVED` defaults.
    #[serde(default)]
    pub default_value: Option<JsonValue>,
    /// `{ data_type, value }` wrapper for `CODED-CONST` / `PHYS-CONST` values.
    #[serde(default)]
    pub constant: Option<JsonValue>,
    /// System-parameter name, present only for `SYSTEM` parameters.
    #[serde(default)]
    pub sysparam: Option<String>,
    /// Where in the *request* a `MATCHING-REQUEST-PARAM` copies from.
    #[serde(default)]
    pub request_byte_position: Option<u32>,
    /// How many bytes a `MATCHING-REQUEST-PARAM` copies.
    #[serde(default)]
    pub byte_length: Option<u32>,
    /// The parameter's DOP.  A handful of records carry an unresolvable DOP
    /// the extractor flags as `{ "#error": ... }`; that deserialises to
    /// `None` here rather than failing the whole file (see [`de_dop`]).
    #[serde(default, deserialize_with = "de_dop")]
    pub dop: Option<Dop>,
}

/// A parameter's ODX kind, normalised.
///
/// `parameter_type` stays a `String` on the wire: an unrecognised kind must
/// deserialise (and be nameable in an error message), not fail the file.
/// Separators are normalised because the extractor spells these hyphenated
/// while some dumps use underscores; the MCD type names never carry a
/// meaningful separator, so the substitution is always safe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    Value,
    PhysConst,
    CodedConst,
    Reserved,
    LengthKey,
    MatchingRequestParam,
    /// Anything else, including a missing `parameter_type`.
    Other,
}

impl ParamKind {
    fn parse(raw: Option<&str>) -> ParamKind {
        let Some(raw) = raw else {
            return ParamKind::Other;
        };
        // Compare separator-insensitively without allocating.
        let norm = |a: &str, b: &str| {
            a.len() == b.len()
                && a.bytes()
                    .zip(b.bytes())
                    .all(|(x, y)| x == y || (matches!(x, b'_' | b'-') && matches!(y, b'_' | b'-')))
        };
        for (name, kind) in [
            ("VALUE", ParamKind::Value),
            ("PHYS-CONST", ParamKind::PhysConst),
            ("CODED-CONST", ParamKind::CodedConst),
            ("RESERVED", ParamKind::Reserved),
            ("LENGTH-KEY", ParamKind::LengthKey),
            ("MATCHING-REQUEST-PARAM", ParamKind::MatchingRequestParam),
        ] {
            if norm(raw, name) {
                return kind;
            }
        }
        ParamKind::Other
    }

    /// Whether the user supplies this parameter's value. `PHYS-CONST` carries
    /// a fixed physical default but stays editable in Output Tests.
    pub fn is_editable(self) -> bool {
        matches!(self, ParamKind::Value | ParamKind::PhysConst)
    }
}

impl Parameter {
    /// This parameter's normalised ODX kind.
    pub fn kind(&self) -> ParamKind {
        ParamKind::parse(self.parameter_type.as_deref())
    }

    /// The name to show for this parameter: the ODIS translation of
    /// `long_name_id` when the extract resolved one, else the MCD engineering
    /// `long_name`.
    pub fn display_name(&self) -> Option<&str> {
        displayed(&self.translated_name, &self.long_name)
    }

    /// Inner scalar of the `{ data_type, value }` wrapper on `default_value`.
    pub fn default_scalar(&self) -> Option<&serde_json::Value> {
        self.default_value.as_ref()?.get("value")
    }
    /// Inner scalar of the `{ data_type, value }` wrapper on `constant`.
    pub fn const_scalar(&self) -> Option<&serde_json::Value> {
        self.constant.as_ref()?.get("value")
    }
    /// The fixed-or-seed scalar for this parameter: `constant` for
    /// `CODED-CONST` / `PHYS-CONST`, otherwise `default_value`.
    pub fn fixed_or_default(&self) -> Option<&serde_json::Value> {
        self.const_scalar().or_else(|| self.default_scalar())
    }
}

/// Lenient deserialiser for `Parameter::dop`.
///
/// In **JSON**, an unresolvable DOP that the extractor replaced with a bare
/// `{ "#error": ... }` object (no `type` tag) deserialises to `None` instead
/// of aborting the file.  In **postcard** the field is a plain `Option<Dop>`
/// (the extractor's `#error` placeholders never reach the binary form), so it
/// is read directly — a binary format cannot buffer into a `serde_json::Value`.
fn de_dop<'de, D>(d: D) -> Result<Option<Dop>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    if d.is_human_readable() {
        let value = Option::<serde_json::Value>::deserialize(d)?;
        Ok(value.and_then(|v| serde_json::from_value(v).ok()))
    } else {
        Option::<Dop>::deserialize(d)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Structure {
    pub long_name: Option<String>,
    pub description: Option<String>,
    pub byte_size: Option<u32>,
    #[serde(default)]
    pub parameters: Vec<Parameter>,
}

// DIDs / Measurement Blocks

/// One MWB / DID entry as it appears in `MWB_*` (and, with the same
/// shape, `ADP_*` / `VRC_*`).  The file is a top-level array.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DidDef {
    pub did: u32,
    pub long_name: Option<String>,
    pub long_name_id: Option<String>,
    /// `long_name_id` resolved through `TRANSLATEDTEXT.csv` at extract time —
    /// the record name ODIS shows.  Use [`DidDef::display_name`].
    #[serde(default)]
    pub translated_name: Option<String>,
    pub description: Option<String>,
    pub byte_position: Option<u32>,
    #[serde(default)]
    pub bit_position: u32,
    pub structure: Structure,
}

impl DidDef {
    /// The DID encoded as a UDS `0x22` data identifier (`u16`).
    pub fn did_u16(&self) -> u16 {
        self.did as u16
    }

    /// The name to show for this record: the ODIS translation of
    /// `long_name_id` when the extract resolved one, else the MCD engineering
    /// `long_name`.
    pub fn display_name(&self) -> Option<&str> {
        displayed(&self.translated_name, &self.long_name)
    }
}

// DTC

/// One entry of a `DTCs/DTCDOP_*` array.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Dtc {
    /// The internal "trouble code" key used by MCD.
    pub trouble_code: u32,
    /// The 6-digit hex DTC string as displayed by VCDS / MCD, e.g.
    /// `"P012300"`.  Empty for the synthetic `0xFFFFFF` "All Supported DTCs"
    /// catch-all entry, which the extractor emits with a `null` code.
    #[serde(deserialize_with = "de_string_or_null")]
    pub dtc: String,
    pub level: u32,
    pub raw_description: Option<String>,
    pub translated_description: Option<String>,
}

/// Deserialise a string field into an empty string when it is absent.
///
/// In **JSON** the extractor may emit `null` (see [`Dtc::dtc`]); a missing
/// value becomes `""`.  In **postcard** the field was serialised as a plain
/// `String`, so it is read directly — reading an `Option<String>` there would
/// misalign the byte stream.
fn de_string_or_null<'de, D>(d: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    if d.is_human_readable() {
        Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
    } else {
        String::deserialize(d)
    }
}

// ECU Variant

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
    /// ODX file identifier (DID `0xF19E`).  Empty when the pattern matches on
    /// `subsystem_part_number` alone — a shape ~120 EVs in the data set use,
    /// where the extractor emits `null` for both id and version.  An empty
    /// identifier must never be treated as a match; see
    /// `mcd_db::patterns::match_variant`.
    #[serde(deserialize_with = "de_string_or_null")]
    pub odx_file_identifier: String,
    /// ODX file version (DID `0xF1A2`).  Empty when the pattern places no
    /// version constraint — the extractor emits `null` in that case.
    #[serde(deserialize_with = "de_string_or_null")]
    pub odx_file_version: String,
    #[serde(default)]
    pub subsystem_part_number: Option<String>,
}

// FreezeFrame

/// One entry of a `FreezeFrame/FF_*` array — the layout of an
/// extended-data record returned by UDS `0x19 0x06`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct FreezeFrameRecord {
    /// Short human label like `"Standard Freeze Frame#1"`.
    pub name: String,
    pub description: Option<String>,
    /// Inclusive low end of the snapshot record-id range this schema covers.
    /// Usually an integer; the extractor occasionally emits a non-numeric
    /// string for a degenerate record — use [`FreezeFrameRecord::id_range`].
    pub lower_limit: JsonValue,
    /// Inclusive high end.  Equal to `lower_limit` for most entries.
    pub upper_limit: JsonValue,
    /// Bytes between the start of the UDS response and the structure payload.
    pub data_offset: u32,
    /// The record's structure.  The JSON key is `obj`.
    #[serde(rename = "obj")]
    pub structure: Structure,
}

impl FreezeFrameRecord {
    /// The `[lower, upper]` record-id range — `None` when either bound is a
    /// non-numeric string (such a record matches no numeric record id).
    pub fn id_range(&self) -> Option<(u32, u32)> {
        Some((
            ff_limit_u32(&self.lower_limit)?,
            ff_limit_u32(&self.upper_limit)?,
        ))
    }
}

/// Coerce a freeze-frame record-id bound (an integer, or a decimal string)
/// to `u32`; `None` for anything non-numeric or out of range.
fn ff_limit_u32(v: &serde_json::Value) -> Option<u32> {
    if let Some(n) = v.as_u64() {
        return u32::try_from(n).ok();
    }
    v.as_str()?.parse().ok()
}

// Basic Settings (BS_)

/// Per-EV basic-settings catalog — the top-level shape of `BS_<ev>`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct BasicSettingsFile {
    /// EV short name, e.g. `"EV_BrakeBoostBoschMQBOMG_005"`.
    pub ev_short_name: String,
    /// Human label, copied from the table object's `long_name` when present.
    #[serde(default)]
    pub long_name: Option<String>,
    pub routines: Vec<Routine>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Routine {
    /// Routine map_key, e.g. `"Initialization_brake_booster"`.
    pub name: String,
    /// 16-bit UDS routine identifier (the high 16 bits are 0).
    pub rid: u32,
    /// Optional human label from the routine's STRUC `long_name`.
    pub long_name: Option<String>,
    /// Request payload schema for `0x31 0x01 <RID> <option_record>`.
    /// `None` when the routine takes no option record.
    pub request: Option<Structure>,
    /// Result payload schema for `0x31 0x03 <RID>`.
    /// `None` when there's no status record defined.
    pub result: Option<Structure>,
}

// Output Tests (Control Actuator Tests / ContrActuaTest)

/// Per-EV output-test catalog — the top-level shape of `OT_<ev>`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct OutputTestsFile {
    /// EV short name, e.g. `"EV_SoundActuaGen2AU64X_004"`.
    pub ev_short_name: String,
    /// Human label, copied from the `TAB_IOContrActuaTest` table's `long_name`.
    #[serde(default)]
    pub long_name: Option<String>,
    pub tests: Vec<OutputTest>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct OutputTest {
    /// Test name, e.g. `"Actuator for structure-borne sound"`.
    pub name: String,
    /// 16-bit UDS IO-Control identifier (the high 16 bits are 0).
    pub did: u32,
    /// Optional human label from the IO-control-data STRUC `long_name`.
    pub long_name: Option<String>,
    /// Whether the `control_data` structure already embeds the UDS
    /// `controlParameter` byte as its first parameter.  When `true` the
    /// caller must NOT prepend a `0x03` (`shortTermAdjustment`) byte — the
    /// encoded record already begins with the control parameter.  Decided by
    /// the extractor from the object graph (`semantic: CONTROLPARAMETER-ID`).
    #[serde(default)]
    pub embeds_control_parameter: bool,
    /// Request payload schema for the `<control_state>` part of
    /// `0x2F <did> 0x03 <control_state>`.  `None` when the test takes no
    /// control-data record.
    pub control_data: Option<Structure>,
}

// Services

/// A service's `CP_RequestAddrMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Addressing {
    /// Sent to the ECU's own request id.
    #[default]
    Physical,
    /// Sent to [`CanAddresses::func_tx`]; every module implementing the
    /// service acts on it.
    Functional,
}

/// One diagnostic service a base variant implements, resolved through its
/// layer stack (`parent_layers_vector` minus each parent's
/// not-inherited-diag-coms list).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DiagService {
    /// MCD service short name, e.g. `"DiagnServi_ClearDiagnInfor"`.
    pub short_name: String,
    pub long_name: Option<String>,
    pub long_name_id: Option<String>,
    #[serde(default)]
    pub translated_name: Option<String>,
    /// MCD semantic tag — `"FAULTCLEAR"`, `"FAULTREAD"`, …
    pub semantic: String,
    #[serde(default)]
    pub addressing: Addressing,
    /// Pool id of the layer that supplied the service, for provenance.
    pub source_layer: String,
    /// The request's parameter list.
    pub request: Option<Structure>,
    /// The positive response's parameter list — the layout to decode a reply
    /// with. Absent when the service declares no positive response.
    #[serde(default)]
    pub pos_response: Option<Structure>,
    /// The request encoded from its database constants and defaults.
    /// `None` when a parameter needs a caller-supplied value.
    #[serde(default, with = "hex_bytes")]
    pub request_bytes: Option<Vec<u8>>,
}

impl DiagService {
    /// ODIS translation, else the MCD long name, else the short name.
    pub fn display_name(&self) -> &str {
        displayed(&self.translated_name, &self.long_name).unwrap_or(&self.short_name)
    }
}

/// Per-base-variant service catalog — the shape of `Services/…/SVC_<bv>`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ServicesFile {
    pub bv_short_name: String,
    pub services: Vec<DiagService>,
}

impl ServicesFile {
    /// Every service carrying `semantic`, in resolution order.
    pub fn by_semantic<'a>(&'a self, semantic: &'a str) -> impl Iterator<Item = &'a DiagService> {
        self.services.iter().filter(move |s| s.semantic == semantic)
    }
}

// Routing

/// Diagnostic application transport for a base variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Protocol {
    /// UDS (ISO 14229) over ISO-TP — the default for all modern ECUs.
    #[default]
    Uds,
    /// VW "KWP2000 on CAN": the UDS-compatible service set over VW TP2.0.
    Kwp2000Tp20,
}

/// VW TP2.0 channel addressing for a base variant — the inputs the `automotive`
/// crate's `tp20` module needs to open a channel. Present only when
/// `protocol == Kwp2000Tp20`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tp20Addressing {
    /// ECU logical (destination) address — e.g. `0x01` for the engine.
    pub dest: u8,
    /// Channel-setup request id (tester → ECU) — e.g. `0x200`.
    #[serde(with = "hex_u32")]
    pub setup_id: u32,
    /// CAN id the ECU transmits from within the connection — e.g. `0x300`.
    #[serde(with = "hex_u32")]
    pub ecu_tx_id: u32,
}

/// DoIP (ISO 13400-2) logical addressing for a base variant, from the
/// `PR_UDSOnIP*` comparams. Present only on platforms with an Ethernet
/// diagnostic stack; the CAN fields stay valid alongside it, since DoIP is an
/// alternative transport for the same UDS base variant rather than a protocol
/// of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoIpAddressing {
    /// `CP_DoIPLogicalEcuAddress` — logical target address of this ECU.
    #[serde(with = "hex_u16")]
    pub ecu_address: u16,
    /// `CP_DoIPLogicalTesterAddress` — the address we claim (platform-wide).
    #[serde(with = "hex_u16")]
    pub tester_address: u16,
}

/// Per-base-variant addressing. For [`Protocol::Uds`] the `tx`/`rx` ISO-TP
/// pair drives the channel; for [`Protocol::Kwp2000Tp20`] the `tp20` field does,
/// and `tx`/`rx` hold the TP2.0 setup request/response ids for reference.
/// `doip` is filled in as well when the platform has an Ethernet stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CanAddresses {
    /// Tester → ECU (physical request ID).
    #[serde(with = "hex_u32")]
    pub tx: u32,
    /// ECU → tester (USDT response ID).
    #[serde(with = "hex_u32")]
    pub rx: u32,
    /// Diagnostic transport — defaults to `Uds` for back-compatibility with
    /// routing tables written before TP2.0 support.
    #[serde(default)]
    pub protocol: Protocol,
    /// TP2.0 channel addressing; `Some` only for [`Protocol::Kwp2000Tp20`].
    #[serde(default)]
    pub tp20: Option<Tp20Addressing>,
    /// DoIP logical addressing; `Some` when the platform has an Ethernet stack.
    #[serde(default)]
    pub doip: Option<DoIpAddressing>,
    /// `CP_CanFuncReqId` — the functional request id (VW: `0x700`) used by
    /// [`Addressing::Functional`] services. Responses still arrive on `rx`.
    #[serde(default, with = "hex_u32_opt")]
    pub func_tx: Option<u32>,
}

/// A base variant's `MCD_DB_LOGICAL_LINK` identity, from the platform's
/// `0.0.0@VI_<platform>.vi` vehicle-information pool.
///
/// The `long_name_id` is the interesting field: `SFT000<hh>`, where `hh` is
/// the VAG address word. The gateway's installation-list node parameters carry
/// the **same** id, so it is the join key from a gateway node to the base
/// variant that node names — and hence to that module's CAN addresses.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogicalLink {
    /// Link short name (`LL_HeadUpDisplUDS`).
    pub short_name: Option<String>,
    /// MCD engineering long name (`Head Up Display UDS`).
    pub long_name: Option<String>,
    /// `SFT000<hh>` — the text id shared with the gateway's node parameters.
    pub long_name_id: Option<String>,
    /// `long_name_id` resolved through `TRANSLATEDTEXT.csv` at extract time
    /// (`Head-Up-Display`).  `None` without a translations file.
    #[serde(default)]
    pub translated_name: Option<String>,
}

impl LogicalLink {
    /// Best display string: the ODIS translation, else the MCD long name.
    pub fn display_name(&self) -> Option<&str> {
        displayed(&self.translated_name, &self.long_name)
    }
}

/// A per-platform table of CAN addresses, one entry per Base Variant —
/// the shape of `Routing/<platform>/routing.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RoutingTable {
    /// Platform short name (`VW37X`, `AU37X`, ...).
    pub platform: String,
    /// BV short name → CAN addresses.
    pub addresses: std::collections::BTreeMap<String, CanAddresses>,
    /// BV short name → its vehicle-information logical link.  Defaulted so a
    /// routing table written before logical links were extracted still loads.
    #[serde(default)]
    pub links: std::collections::BTreeMap<String, LogicalLink>,
}

/// serde adapter for a CAN identifier.  In JSON it reads/writes a `0xNNN`
/// hex string so the file reads the way CAN IDs are always thought of; in a
/// binary format it stays a compact native `u32`.
mod hex_u32 {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &u32, s: S) -> Result<S::Ok, S::Error> {
        if s.is_human_readable() {
            s.serialize_str(&format!("0x{v:X}"))
        } else {
            s.serialize_u32(*v)
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
        if d.is_human_readable() {
            let s = String::deserialize(d)?;
            let body = s
                .strip_prefix("0x")
                .or_else(|| s.strip_prefix("0X"))
                .unwrap_or(&s);
            u32::from_str_radix(body, 16).map_err(serde::de::Error::custom)
        } else {
            u32::deserialize(d)
        }
    }
}

/// [`hex_u32`]'s 16-bit twin, for DoIP logical addresses.
mod hex_u16 {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &u16, s: S) -> Result<S::Ok, S::Error> {
        if s.is_human_readable() {
            s.serialize_str(&format!("0x{v:04X}"))
        } else {
            s.serialize_u16(*v)
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
        if d.is_human_readable() {
            let s = String::deserialize(d)?;
            let body = s
                .strip_prefix("0x")
                .or_else(|| s.strip_prefix("0X"))
                .unwrap_or(&s);
            u16::from_str_radix(body, 16).map_err(serde::de::Error::custom)
        } else {
            u16::deserialize(d)
        }
    }
}

/// [`hex_u32`] for an optional id.
mod hex_u32_opt {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &Option<u32>, s: S) -> Result<S::Ok, S::Error> {
        match (v, s.is_human_readable()) {
            (Some(v), true) => s.serialize_some(&format!("0x{v:X}")),
            (Some(v), false) => s.serialize_some(v),
            (None, _) => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
        if d.is_human_readable() {
            let Some(s) = Option::<String>::deserialize(d)? else {
                return Ok(None);
            };
            let body = s
                .strip_prefix("0x")
                .or_else(|| s.strip_prefix("0X"))
                .unwrap_or(&s);
            u32::from_str_radix(body, 16)
                .map(Some)
                .map_err(serde::de::Error::custom)
        } else {
            Option::<u32>::deserialize(d)
        }
    }
}
/// serde adapter for an optional raw payload: a `"14FFFFFF"` hex string in
/// JSON, plain bytes in a binary format.
mod hex_bytes {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &Option<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        match (v, s.is_human_readable()) {
            (Some(bytes), true) => {
                let mut out = String::with_capacity(bytes.len() * 2);
                for b in bytes {
                    out.push_str(&format!("{b:02X}"));
                }
                s.serialize_some(&out)
            }
            (Some(bytes), false) => s.serialize_some(bytes),
            (None, _) => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<u8>>, D::Error> {
        if d.is_human_readable() {
            let Some(s) = Option::<String>::deserialize(d)? else {
                return Ok(None);
            };
            if s.len() % 2 != 0 {
                return Err(serde::de::Error::custom("odd-length hex payload"));
            }
            (0..s.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(serde::de::Error::custom))
                .collect::<Result<Vec<u8>, _>>()
                .map(Some)
        } else {
            Option::<Vec<u8>>::deserialize(d)
        }
    }
}

// Tests

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A `DidDef` exercising every format-aware spot: a TEXTTABLE leaf with
    /// `JsonValue` compu-scale limits, a `Limit` constraint, a `default_value`
    /// wrapper, and a nested `Dop`.
    fn sample_did() -> DidDef {
        let leaf = LeafDop {
            coded_base_data_type: "A_UINT32".into(),
            bit_length: Some(8),
            compu_category: "TEXTTABLE".into(),
            compu_scales: vec![CompuScale {
                lower_limit: JsonValue(json!(0)),
                upper_limit: JsonValue(json!(1)),
                long_name: Some("OFF".into()),
                long_name_id: Some("MAS00001".into()),
                translated_name: Some("off".into()),
                coded_lower_limit: None,
                coded_upper_limit: None,
                physical_lower_limit: None,
                physical_upper_limit: None,
                formula: None,
            }],
            internal_constraint: Some(Constraint {
                lower_limit: Some(Limit::Closed {
                    value: JsonValue(json!(0)),
                }),
                upper_limit: Some(Limit::Infinite),
                scale_constraints: vec![],
            }),
            ..LeafDop::default()
        };
        DidDef {
            did: 0x1234,
            long_name: Some("Sample".into()),
            long_name_id: None,
            translated_name: None,
            description: None,
            byte_position: None,
            bit_position: 0,
            structure: Structure {
                long_name: Some("Sample Structure".into()),
                description: None,
                byte_size: Some(1),
                parameters: vec![Parameter {
                    long_name: Some("p0".into()),
                    long_name_id: Some("SFT00001".into()),
                    translated_name: Some("Engine electronics".into()),
                    description: None,
                    short_name: None,
                    byte_position: Some(0),
                    bit_position: 0,
                    parameter_type: Some("VALUE".into()),
                    default_value: Some(JsonValue(json!({ "data_type": "A_UINT32", "value": 3 }))),
                    constant: None,
                    sysparam: None,
                    request_byte_position: None,
                    byte_length: None,
                    dop: Some(Dop::Leaf(Box::new(leaf))),
                }],
            },
        }
    }

    #[test]
    fn json_shape_is_unchanged() {
        let did = sample_did();
        let text = serde_json::to_string(&did).unwrap();
        // `Dop` / `Limit` stay internally tagged in JSON.
        assert!(text.contains(r#""type":"DOP""#), "{text}");
        assert!(text.contains(r#""type":"CLOSED""#), "{text}");
        assert!(text.contains(r#""type":"INFINITE""#), "{text}");
        // `JsonValue` stays a bare value, `CanAddresses` a hex string.
        assert!(text.contains(r#""value":3"#), "{text}");
        // Resolved ODIS names ride alongside the MCD engineering names.
        assert!(
            text.contains(r#""translated_name":"Engine electronics""#),
            "{text}"
        );

        let back: DidDef = serde_json::from_str(&text).unwrap();
        assert_eq!(
            serde_json::to_value(&did).unwrap(),
            serde_json::to_value(&back).unwrap()
        );
    }

    #[test]
    fn postcard_roundtrips_to_identical_json() {
        let did = sample_did();
        let bytes = postcard::to_stdvec(&did).unwrap();
        let back: DidDef = postcard::from_bytes(&bytes).unwrap();
        // The binary round-trip must reproduce exactly the same logical value.
        assert_eq!(
            serde_json::to_value(&did).unwrap(),
            serde_json::to_value(&back).unwrap()
        );
    }

    #[test]
    fn postcard_routing_table_roundtrips() {
        let mut table = RoutingTable {
            platform: "VW37X".into(),
            ..RoutingTable::default()
        };
        let uds = CanAddresses {
            tx: 0x7E0,
            rx: 0x7E8,
            ..Default::default()
        };
        let kwp = CanAddresses {
            tx: 0x200,
            rx: 0x201,
            protocol: Protocol::Kwp2000Tp20,
            tp20: Some(Tp20Addressing {
                dest: 0x01,
                setup_id: 0x200,
                ecu_tx_id: 0x300,
            }),
            doip: None,
            func_tx: None,
        };
        let doip = CanAddresses {
            tx: 0x17FC0076,
            rx: 0x17FE0076,
            doip: Some(DoIpAddressing {
                ecu_address: 0x3076,
                tester_address: 0x0E80,
            }),
            ..Default::default()
        };
        table.addresses.insert("BV_X".into(), uds);
        table.addresses.insert("BV_KWP".into(), kwp);
        table.addresses.insert("BV_ETH".into(), doip);
        let link = LogicalLink {
            short_name: Some("LL_X".into()),
            long_name: Some("X UDS".into()),
            long_name_id: Some("SFT00001".into()),
            translated_name: Some("Engine electronics".into()),
        };
        table.links.insert("BV_X".into(), link.clone());
        let bytes = postcard::to_stdvec(&table).unwrap();
        let back: RoutingTable = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(back.addresses["BV_X"], uds);
        assert_eq!(back.addresses["BV_KWP"], kwp);
        assert_eq!(back.addresses["BV_ETH"], doip);
        assert_eq!(back.links["BV_X"], link);
    }

    #[test]
    fn a_doip_address_is_hex_in_json_and_native_in_postcard() {
        let addr = CanAddresses {
            tx: 0x17FC0076,
            rx: 0x17FE0076,
            doip: Some(DoIpAddressing {
                ecu_address: 0x3076,
                tester_address: 0x0E80,
            }),
            ..Default::default()
        };
        let json = serde_json::to_value(addr).unwrap();
        assert_eq!(json["doip"]["ecu_address"], "0x3076");
        assert_eq!(json["doip"]["tester_address"], "0x0E80");
        assert_eq!(serde_json::from_value::<CanAddresses>(json).unwrap(), addr);

        let bytes = postcard::to_stdvec(&addr).unwrap();
        assert_eq!(postcard::from_bytes::<CanAddresses>(&bytes).unwrap(), addr);
    }

    #[test]
    fn routing_table_without_links_still_loads() {
        // Tables written before logical links were extracted omit `links`.
        let json = r#"{"platform":"X","addresses":{}}"#;
        let table: RoutingTable = serde_json::from_str(json).unwrap();
        assert!(table.links.is_empty());
    }

    #[test]
    fn routing_entry_without_protocol_field_defaults_to_uds() {
        // Tables written before TP2.0/DoIP support omit these fields.
        let addr: CanAddresses = serde_json::from_str(r#"{"tx":"0x7E0","rx":"0x7E8"}"#).unwrap();
        assert_eq!(addr.protocol, Protocol::Uds);
        assert_eq!(addr.tp20, None);
        assert_eq!(addr.doip, None);
    }
}
