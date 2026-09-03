//! Structures and their parameters.

use serde::{Deserialize, Serialize};

use crate::{displayed, Dop, JsonValue};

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
    pub translated_name: Option<String>,
    pub description: Option<String>,
    /// MCD parameter `short_name` (`Param_…`). Needed for LENGTH-KEY pairing:
    /// a `PARAM-LENGTH-INFO-TYPE` DOP's `length_key_short_name` references
    /// the LENGTH-KEY parameter by this name.
    pub short_name: Option<String>,
    pub byte_position: Option<u32>,
    #[serde(default)]
    pub bit_position: u32,
    pub parameter_type: Option<String>,
    /// `{ data_type, value }` wrapper for `VALUE` / `RESERVED` defaults.
    pub default_value: Option<JsonValue>,
    /// `{ data_type, value }` wrapper for `CODED-CONST` / `PHYS-CONST` values.
    pub constant: Option<JsonValue>,
    /// System-parameter name, present only for `SYSTEM` parameters.
    pub sysparam: Option<String>,
    /// Where in the *request* a `MATCHING-REQUEST-PARAM` copies from.
    pub request_byte_position: Option<u32>,
    /// How many bytes a `MATCHING-REQUEST-PARAM` copies.
    pub byte_length: Option<u32>,
    /// The parameter's DOP.  A handful of records carry an unresolvable DOP
    /// the extractor flags as `{ "#error": ... }`; that deserialises to
    /// `None` here rather than failing the whole file (see [`de_dop`]).
    #[serde(default, deserialize_with = "de_dop")]
    pub dop: Option<Dop>,
}

/// A parameter's ODX kind, normalised.
///
/// `parameter_type` stays a `String` on the wire so unknown kinds still load;
/// `-`/`_` are treated as equal.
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

/// JSON: an extractor `{ "#error": … }` placeholder becomes `None` instead of
/// failing the file. Postcard never carries one, so it reads a plain
/// `Option<Dop>`.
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
