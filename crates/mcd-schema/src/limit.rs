//! Constraint endpoints and constraints.

use serde::{Deserialize, Serialize};

use crate::JsonValue;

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
