//! Internal helpers shared by every `parse_dop` sub-routine: typed-field
//! accessors over the `mcd_objects::Value` tree, generic `Value → JSON`
//! conversion, and a small set of float/string formatters with exact output
//! formatting (see each formatter's doc for the precise format it produces).

use mcd_objects::Value;
use serde_json::{Map, Number, Value as J};

use crate::error::{ExtractError, Result};

pub(super) type JMap = Map<String, J>;

pub(super) fn perr(msg: impl Into<String>) -> ExtractError {
    ExtractError::parse(msg.into())
}

// ─── Value accessors ────────────────────────────────────────────────────────

/// Optional field (`dop.get('key')`).
pub(super) fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_obj().and_then(|o| o.get(key))
}

/// Required field (`dop['key']`).
pub(super) fn req<'a>(v: &'a Value, key: &str) -> Result<&'a Value> {
    field(v, key).ok_or_else(|| perr(format!("missing field '{key}'")))
}

pub(super) fn has(v: &Value, key: &str) -> bool {
    v.as_obj().is_some_and(|o| o.contains(key))
}

pub(super) fn req_str<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    req(v, key)?
        .as_str()
        .ok_or_else(|| perr(format!("field '{key}' is not a string")))
}

pub(super) fn req_int(v: &Value, key: &str) -> Result<i64> {
    req(v, key)?
        .as_int()
        .ok_or_else(|| perr(format!("field '{key}' is not an integer")))
}

// ─── Value → JSON ───────────────────────────────────────────────────────────

/// Uppercase, separator-free hex.
pub(super) fn bytes_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

/// Generic `mcd_objects::Value` → JSON. Non-finite floats become `null`
/// (strict JSON); byte blobs become hex strings.
pub(crate) fn to_json(v: &Value) -> J {
    match v {
        Value::Null => J::Null,
        Value::Bool(b) => J::Bool(*b),
        Value::Int(i) => J::Number((*i).into()),
        Value::Float(f) => Number::from_f64(*f).map(J::Number).unwrap_or(J::Null),
        Value::Str(s) => J::String(s.clone()),
        Value::Bytes(b) => J::String(bytes_hex(b)),
        Value::List(l) => J::Array(l.iter().map(to_json).collect()),
        Value::Obj(o) => J::Object(o.iter().map(|(k, v)| (k.to_string(), to_json(v))).collect()),
    }
}

// ─── Number / string formatters ─────────────────────────────────────────────

/// Python `'{}'.format(float)`. Rust's `{:?}` matches the digits and the
/// e-notation threshold, but Python zero-pads the exponent to two digits and
/// always writes its sign (`e-06`, `e+20`) — normalize that.
pub(super) fn fmt_f64(f: f64) -> String {
    let s = format!("{f:?}");
    match s.split_once('e') {
        None => s,
        Some((mantissa, exp)) => {
            let (sign, digits) = match exp.strip_prefix('-') {
                Some(d) => ('-', d),
                None => ('+', exp.strip_prefix('+').unwrap_or(exp)),
            };
            format!("{mantissa}e{sign}{digits:0>2}")
        }
    }
}

/// Strip a leading `e` enum prefix.
pub(super) fn strip_e(s: &str) -> &str {
    s.strip_prefix('e').unwrap_or(s)
}

/// Strip the `eLIMIT_` prefix of a limit-type token.
pub(super) fn strip_limit(s: &str) -> &str {
    s.strip_prefix("eLIMIT_").unwrap_or(s)
}

/// A coefficient list (`compu_numerator` / `compu_denominator`) as `f64`s.
pub(super) fn coeffs(v: &Value) -> Vec<f64> {
    match v {
        Value::List(l) => l
            .iter()
            .map(|x| match x {
                Value::Float(f) => *f,
                Value::Int(i) => *i as f64,
                _ => 0.0,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// `polynomial_to_string` — ascending-power terms joined with ` + `.
pub(super) fn polynomial_to_string(coefficients: &[f64]) -> String {
    let mut terms = Vec::new();
    for (power, &c) in coefficients.iter().enumerate() {
        if c == 0.0 {
            continue;
        }
        terms.push(match power {
            0 => fmt_f64(c),
            1 => format!("{} * x", fmt_f64(c)),
            n => format!("{} * x**{n}", fmt_f64(c)),
        });
    }
    if terms.is_empty() {
        "0".to_string()
    } else {
        terms.join(" + ")
    }
}
