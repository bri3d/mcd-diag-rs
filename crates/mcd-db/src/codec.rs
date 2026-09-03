//! DOP decoder: turn a raw UDS response payload into a structured set of
//! `(parameter display name, decoded value)` rows according to a `DidDef`.
//!
//! Tolerant by design: every parameter yields a row, and a broken decode is
//! reported as [`DecodedValue::Error`] so the GUI can show partial data.

use crate::model::{CompuScale, DidDef, Dop, LeafDop, MuxCase, Parameter, Structure};
use crate::scalar;

// ─── Decoded value ──────────────────────────────────────────────────────────

/// One row in the decoded output.
#[derive(Debug, Clone)]
pub struct DecodedRow {
    /// Indentation depth, for nested STRUCTURE / END-OF-PDU rendering.
    pub depth: u8,
    /// Full dotted parameter path (e.g. `"Data.SWaP-cancellation"`).
    pub path: String,
    /// Human-readable name from the database.
    pub name: String,
    /// Decoded display value.
    pub value: DecodedValue,
    /// Optional units (from the leaf DOP).
    pub unit: Option<String>,
    /// Bit offset within the parent block (for debugging / display).
    pub bit_offset: u32,
    /// Bit length, when applicable.
    pub bit_length: Option<u32>,
}

#[derive(Debug, Clone)]
pub enum DecodedValue {
    /// Plain integer (no compu method or after IDENTICAL).
    Int(i64),
    UInt(u64),
    /// LINEAR-scaled physical value.
    Float(f64),
    Text(String),
    /// Variable-length raw byte field — an `A_BYTEFIELD` /
    /// `MIN-MAX-LENGTH-TYPE` leaf with no fixed `bit_length`.  Rendered as a
    /// space-separated hex string.
    Bytes(Vec<u8>),
    /// TEXTTABLE match, with the underlying numeric code.
    Enum {
        code: i64,
        label: String,
    },
    /// Reserved / padding parameter.
    Reserved,
    /// Decode failed; the message explains why.
    Error(String),
}

impl DecodedValue {
    pub fn display(&self) -> String {
        match self {
            DecodedValue::Int(v) => v.to_string(),
            DecodedValue::UInt(v) => v.to_string(),
            DecodedValue::Float(v) => v.to_string(),
            DecodedValue::Text(s) => s.clone(),
            DecodedValue::Bytes(b) => b
                .iter()
                .map(|x| format!("{x:02X}"))
                .collect::<Vec<_>>()
                .join(" "),
            DecodedValue::Enum { code, label } => format!("{label} ({code})"),
            DecodedValue::Reserved => "<reserved>".to_string(),
            DecodedValue::Error(e) => format!("<error: {e}>"),
        }
    }
}

// ─── Public API ─────────────────────────────────────────────────────────────

/// Decode a UDS response payload for a single DID definition.
///
/// `data` is the raw payload *after* stripping the UDS response service ID
/// (0x62) and the 2-byte DID echo.
pub fn decode_did(def: &DidDef, data: &[u8]) -> Vec<DecodedRow> {
    decode_structure_into(&def.structure, data)
}

/// Decode a stand-alone structure (useful for Adapts / Coding records and
/// Basic-Settings / Output-Test payloads).
pub fn decode_structure_into(structure: &Structure, data: &[u8]) -> Vec<DecodedRow> {
    let mut out = Vec::new();
    decode_structure(structure, data, 0, "", &mut out);
    out
}

/// Decode one parameter on its own against `data` (positions are absolute).
/// The first row it yields — a leaf's value, or an aggregate's marker.
pub fn decode_parameter_into(param: &Parameter, data: &[u8]) -> Option<DecodedRow> {
    let mut out = Vec::new();
    decode_parameter(param, data, 0, "", &mut out);
    out.into_iter().next()
}

// ─── Internals ──────────────────────────────────────────────────────────────

/// Cap on repeated-field elements, so a runaway element size cannot flood
/// the output.
const MAX_ITEMS: usize = 256;

fn decode_structure(
    structure: &Structure,
    data: &[u8],
    depth: u8,
    path_prefix: &str,
    out: &mut Vec<DecodedRow>,
) {
    for param in &structure.parameters {
        decode_parameter(param, data, depth, path_prefix, out);
    }
}

/// Build a non-leaf row: a nested-structure / repeating-field marker, or a
/// decode error.  These never carry a unit or a bit length.
fn marker_row(
    depth: u8,
    path: impl Into<String>,
    name: impl Into<String>,
    value: DecodedValue,
    bit_offset: u32,
) -> DecodedRow {
    DecodedRow {
        depth,
        path: path.into(),
        name: name.into(),
        value,
        unit: None,
        bit_offset,
        bit_length: None,
    }
}

fn decode_parameter(
    param: &Parameter,
    data: &[u8],
    depth: u8,
    path_prefix: &str,
    out: &mut Vec<DecodedRow>,
) {
    // The ODIS name when the extract resolved one; the MCD engineering
    // `long_name` otherwise (see `Parameter::display_name`).
    let name = param.display_name().unwrap_or_default().to_string();
    let path = if path_prefix.is_empty() {
        name.clone()
    } else {
        format!("{path_prefix}.{name}")
    };
    let byte_pos = param.byte_position.unwrap_or(0);

    // RESERVED parameters: emit a placeholder row so the user can see them.
    if param.parameter_type.as_deref() == Some("RESERVED") {
        out.push(marker_row(
            depth,
            path,
            name,
            DecodedValue::Reserved,
            byte_pos * 8 + param.bit_position,
        ));
        return;
    }

    // MATCHING-REQUEST-PARAM: a slice of the request echoed back, with no DOP
    // — `byte_length` is the whole layout, so emit the bytes.
    if param.parameter_type.as_deref() == Some("MATCHING-REQUEST-PARAM") {
        let len = param.byte_length.unwrap_or(0) as usize;
        let start = byte_pos as usize;
        let value = match data.get(start..start + len) {
            Some(slice) => DecodedValue::Bytes(slice.to_vec()),
            None => DecodedValue::Error("echoed request slice past the end".into()),
        };
        out.push(marker_row(depth, path, name, value, byte_pos * 8));
        return;
    }

    let Some(dop) = param.dop.as_ref() else {
        out.push(marker_row(
            depth,
            path,
            name,
            DecodedValue::Error("no DOP".into()),
            byte_pos * 8 + param.bit_position,
        ));
        return;
    };

    match dop {
        Dop::Leaf(leaf) => {
            let value = decode_leaf(leaf, data, byte_pos, param.bit_position);
            let unit = leaf
                .units
                .as_ref()
                .and_then(|u| u.label())
                .map(str::to_string);
            out.push(DecodedRow {
                depth,
                path,
                name,
                value,
                unit,
                bit_offset: byte_pos * 8 + param.bit_position,
                bit_length: leaf.bit_length,
            });
        }
        Dop::Structure(inner) => {
            // Nested structure with a relative byte offset.
            out.push(marker_row(
                depth,
                path.clone(),
                name.clone(),
                DecodedValue::Text("(structure)".into()),
                byte_pos * 8,
            ));
            let sub = if (byte_pos as usize) < data.len() {
                &data[byte_pos as usize..]
            } else {
                &[][..]
            };
            decode_structure(inner, sub, depth + 1, &path, out);
        }
        Dop::EndOfPdu { structure, .. } => {
            out.push(marker_row(
                depth,
                path.clone(),
                name.clone(),
                DecodedValue::Text("(repeating)".into()),
                byte_pos * 8,
            ));
            let start = byte_pos as usize;
            match structure.byte_size.unwrap_or(0) as usize {
                // No element size: the remainder is one element.
                0 if start < data.len() => {
                    decode_structure(structure, &data[start..], depth + 1, &path, out)
                }
                0 => {}
                elem => decode_repeated(structure, data, start, elem, MAX_ITEMS, depth, &path, out),
            }
        }
        Dop::StaticField { .. }
        | Dop::DynamicLengthField { .. }
        | Dop::DynamicEndmarkerField { .. } => {
            // Fixed-size items; a dynamic field runs until the data ends
            // (`termination_value` is ignored — rare in VW MWBs).
            let (label, item_size, max_items) = match dop {
                Dop::StaticField {
                    fixed_number_of_items,
                    item_byte_size,
                    ..
                } => (
                    "static field",
                    *item_byte_size,
                    fixed_number_of_items.unwrap_or(0) as usize,
                ),
                Dop::DynamicLengthField { item_byte_size, .. } => {
                    ("dynamic field", *item_byte_size, MAX_ITEMS)
                }
                _ => ("dynamic field", None, MAX_ITEMS),
            };
            let Some(structure) = dop.child_structure() else {
                out.push(marker_row(
                    depth,
                    path,
                    name,
                    DecodedValue::Error(format!("{label} without structure")),
                    byte_pos * 8,
                ));
                return;
            };
            out.push(marker_row(
                depth,
                path.clone(),
                name.clone(),
                DecodedValue::Text(format!("({label})")),
                byte_pos * 8,
            ));
            let elem = item_size.or(structure.byte_size).unwrap_or(0) as usize;
            let start = byte_pos as usize;
            decode_repeated(structure, data, start, elem, max_items, depth, &path, out);
        }
        Dop::Mux {
            byte_position,
            switch_key,
            cases,
            default_case,
        } => {
            let key_start = byte_position.unwrap_or(byte_pos) as usize;
            let key = if key_start < data.len() {
                decode_leaf(switch_key, &data[key_start..], 0, 0)
            } else {
                DecodedValue::Error("MUX key out of range".into())
            };
            let key_num: Option<i64> = match &key {
                DecodedValue::UInt(v) => Some(*v as i64),
                DecodedValue::Int(v) => Some(*v),
                DecodedValue::Enum { code, .. } => Some(*code),
                _ => None,
            };
            out.push(DecodedRow {
                depth,
                path: path.clone(),
                name: name.clone(),
                value: key.clone(),
                unit: None,
                bit_offset: (key_start as u32) * 8,
                bit_length: switch_key.bit_length,
            });
            let matched = key_num.and_then(|k| cases.iter().find(|c| mux_case_matches(c, k)));
            let chosen = matched.or(default_case.as_deref());
            if let Some(case) = chosen {
                if let Some(s) = case.structure.as_ref() {
                    let sub = if key_start < data.len() {
                        &data[key_start..]
                    } else {
                        &[][..]
                    };
                    decode_structure(s, sub, depth + 1, &path, out);
                }
            }
        }
    }
}

/// Decode `structure` over consecutive `elem_size`-byte slices of `data`
/// from `start`, stopping at the data's end or after `max_items` elements.
#[allow(clippy::too_many_arguments)]
fn decode_repeated(
    structure: &Structure,
    data: &[u8],
    start: usize,
    elem_size: usize,
    max_items: usize,
    depth: u8,
    path: &str,
    out: &mut Vec<DecodedRow>,
) {
    if elem_size == 0 {
        return;
    }
    for i in 0..max_items.min(MAX_ITEMS) {
        let off = start + i * elem_size;
        let Some(slice) = data.get(off..off + elem_size) else {
            break;
        };
        decode_structure(structure, slice, depth + 1, &format!("{path}[{i}]"), out);
    }
}

fn mux_case_matches(c: &MuxCase, key: i64) -> bool {
    in_range(
        c.lower_limit.as_deref().and_then(scalar::json_i64),
        c.upper_limit.as_deref().and_then(scalar::json_i64),
        key,
    )
}

// ─── Leaf DOP decode ────────────────────────────────────────────────────────

fn decode_leaf(dop: &LeafDop, data: &[u8], byte_pos: u32, bit_pos: u32) -> DecodedValue {
    // Strings — read N bytes from byte_pos, length in bits / 8.
    if dop.is_text() {
        let start = byte_pos as usize;
        let bytes = match dop.diag_coded_type.as_str() {
            "MIN-MAX-LENGTH-TYPE" => {
                if start >= data.len() {
                    return DecodedValue::Error("text out of range".into());
                }
                &data[start..]
            }
            _ => {
                let len = dop.bit_length.unwrap_or(0) as usize / 8;
                if len == 0 || start + len > data.len() {
                    return DecodedValue::Error("text length out of range".into());
                }
                &data[start..start + len]
            }
        };
        // Strip trailing NULs / spaces.
        let trimmed_end = bytes
            .iter()
            .rposition(|&b| b != 0)
            .map(|i| i + 1)
            .unwrap_or(0);
        let text = match dop.encoding.as_deref() {
            Some("ISO-8859-1") | None => bytes[..trimmed_end]
                .iter()
                .map(|&b| b as char)
                .collect::<String>(),
            _ => String::from_utf8_lossy(&bytes[..trimmed_end]).into_owned(),
        };
        return DecodedValue::Text(text.trim_end().to_string());
    }

    let bit_length = match dop.bit_length {
        Some(b) => b,
        None => {
            // No fixed bit_length: a variable-length byte field; take the
            // rest of the payload.
            let start = byte_pos as usize;
            return DecodedValue::Bytes(data.get(start..).unwrap_or(&[]).to_vec());
        }
    };

    // Extract the raw integer.
    let raw = match scalar::read_bits(
        data,
        byte_pos as usize,
        bit_pos,
        bit_length,
        dop.is_big_endian(),
    ) {
        Ok(v) => v,
        Err(e) => return DecodedValue::Error(e),
    };

    // MCD may declare a mask wider than bit_length; honour it.
    let raw = dop
        .bit_mask
        .as_deref()
        .and_then(scalar::parse_hex_u64)
        .filter(|m| *m != 0)
        .map_or(raw, |m| raw & m);

    let signed = dop.coded_base_data_type == "A_INT32" || dop.encoding.as_deref() == Some("2C");
    let int_val = if signed {
        sign_extend(raw, bit_length)
    } else {
        raw as i64
    };

    apply_compu(dop, int_val, raw, signed)
}

fn apply_compu(dop: &LeafDop, signed: i64, raw: u64, is_signed: bool) -> DecodedValue {
    // Raw fallback for LINEAR without a usable formula, IDENTICAL, or unknown.
    let raw_value = || {
        if is_signed {
            DecodedValue::Int(signed)
        } else {
            DecodedValue::UInt(raw)
        }
    };
    match dop.compu_category.as_str() {
        "TEXTTABLE" => {
            // Match exact / range lookups.
            for scale in &dop.compu_scales {
                if scale_matches(scale, signed) {
                    let label = scale.display_name().unwrap_or_default().to_string();
                    return DecodedValue::Enum {
                        code: signed,
                        label,
                    };
                }
            }
            if let Some(default) = &dop.compu_default_value {
                return DecodedValue::Enum {
                    code: signed,
                    label: default.clone(),
                };
            }
            DecodedValue::Int(signed)
        }
        "LINEAR" => {
            let formula = dop.compu_scale.as_ref().map(|s| s.formula.as_str());
            if let Some(f) = formula {
                if let Some(v) = apply_linear_formula(f, signed as f64) {
                    return DecodedValue::Float(v);
                }
            }
            raw_value()
        }
        _ => raw_value(),
    }
}

fn scale_matches(scale: &CompuScale, v: i64) -> bool {
    in_range(
        scalar::json_i64(&scale.lower_limit),
        scalar::json_i64(&scale.upper_limit),
        v,
    )
}

/// `lo..=hi` when both bounds exist; a lone bound is an exact match.
fn in_range(lo: Option<i64>, hi: Option<i64>, v: i64) -> bool {
    match (lo, hi) {
        (Some(l), Some(h)) => v >= l && v <= h,
        (Some(l), None) => v == l,
        (None, Some(h)) => v == h,
        _ => false,
    }
}

/// Linear formula evaluator for the narrow grammar the dump emits:
/// `"(A + (x * B)) / C"` and its trivial reorderings.  Returns `None` if
/// the formula doesn't match that shape.
pub fn apply_linear_formula(formula: &str, x: f64) -> Option<f64> {
    // Split at the top-level '/' to isolate the denominator (default 1).
    let (lhs, denom) = match split_at_top_op(formula.trim(), '/') {
        Some((l, r)) => (l.trim(), r.trim().parse::<f64>().ok()?),
        None => (formula.trim(), 1.0),
    };
    let lhs = strip_outer_parens(lhs);
    // Split at top-level '+' or '-' for the additive offset.
    let (a, mul_part, sign) = if let Some((a, m)) = split_at_top_op(lhs, '+') {
        (a.trim(), m.trim(), 1.0)
    } else if let Some((a, m)) = split_at_top_op(lhs, '-') {
        (a.trim(), m.trim(), -1.0)
    } else {
        // No offset — treat whole `lhs` as the multiplication part.
        ("0", lhs, 1.0)
    };
    let a: f64 = a.parse().ok()?;
    let mul = strip_outer_parens(mul_part);
    // Multiplication part: "x", "x * B", "B * x", or just a constant.
    let b: f64 = if mul == "x" {
        1.0
    } else if let Some((l, r)) = split_at_top_op(mul, '*') {
        let (l, r) = (l.trim(), r.trim());
        if l == "x" {
            r.parse().ok()?
        } else if r == "x" {
            l.parse().ok()?
        } else {
            return None;
        }
    } else {
        // No `x` at all → constant offset of `a + mul / denom`.
        let extra: f64 = mul.parse().ok()?;
        return Some((a + sign * extra) / denom);
    };
    Some((a + sign * (x * b)) / denom)
}

/// Invert a linear `compu_scale` formula: given a physical value `y`,
/// return the coded value `x` such that [`apply_linear_formula`]`(f, x)`
/// would yield `y`.  Returns `None` if the formula is unparseable or maps
/// every coded value to the same physical value (no inverse).
///
/// Every formula [`apply_linear_formula`] accepts is affine in `x`, so we
/// recover the slope and intercept by sampling the forward map at `0` and
/// `1` rather than re-parsing the coefficients.
pub fn invert_linear_formula(formula: &str, y: f64) -> Option<f64> {
    let intercept = apply_linear_formula(formula, 0.0)?;
    let slope = apply_linear_formula(formula, 1.0)? - intercept;
    if slope == 0.0 {
        return None;
    }
    Some((y - intercept) / slope)
}

/// Strip one fully-balanced wrapping `( ... )`, repeatedly.
fn strip_outer_parens(s: &str) -> &str {
    let mut s = s.trim();
    loop {
        if !s.starts_with('(') || !s.ends_with(')') {
            return s;
        }
        // Confirm the leading `(` matches the trailing `)` and not some
        // nested pair.
        let bytes = s.as_bytes();
        let mut depth = 0i32;
        let mut balanced_to_end = true;
        for (i, &b) in bytes.iter().enumerate() {
            match b {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 && i + 1 != bytes.len() {
                        balanced_to_end = false;
                        break;
                    }
                }
                _ => {}
            }
        }
        if balanced_to_end && depth == 0 {
            s = s[1..s.len() - 1].trim();
        } else {
            return s;
        }
    }
}

/// Split `s` at the rightmost top-level (paren-depth 0) occurrence of `op`.
/// Right-most matters for left-associative operators like `/` so we get
/// `"(a/b)/c"` → (`(a/b)`, `c`).
fn split_at_top_op(s: &str, op: char) -> Option<(&str, &str)> {
    let mut depth = 0i32;
    let mut split = None;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            other if other == op && depth == 0 => split = Some(i),
            _ => {}
        }
    }
    split.map(|i| (&s[..i], &s[i + 1..]))
}

// ─── Bit-field extraction ───────────────────────────────────────────────────

fn sign_extend(raw: u64, bits: u32) -> i64 {
    if bits == 0 || bits >= 64 {
        return raw as i64;
    }
    let sign_bit = 1u64 << (bits - 1);
    if raw & sign_bit != 0 {
        let mask = (!0u64) << bits;
        (raw | mask) as i64
    } else {
        raw as i64
    }
}

// ─── Tests ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_formula() {
        let f = "(0.0 + (x * 0.03125)) / 1.0";
        assert!((apply_linear_formula(f, 32.0).unwrap() - 1.0).abs() < 1e-9);
        let f = "(1.0 + (x * 2.0)) / 4.0";
        assert!((apply_linear_formula(f, 3.0).unwrap() - 1.75).abs() < 1e-9);
    }

    #[test]
    fn invert_linear() {
        // Round-trips the forward formula: encode(decode(x)) == x.
        let f = "(0.0 + (x * 0.03125)) / 1.0";
        assert!((invert_linear_formula(f, 1.0).unwrap() - 32.0).abs() < 1e-9);
        let f = "(1.0 + (x * 2.0)) / 4.0";
        assert!((invert_linear_formula(f, 1.75).unwrap() - 3.0).abs() < 1e-9);
        // A constant formula (no `x`) has no inverse.
        assert!(invert_linear_formula("5.0 / 1.0", 5.0).is_none());
    }

    #[test]
    fn sign_ext() {
        assert_eq!(sign_extend(0xFF, 8), -1);
        assert_eq!(sign_extend(0x7F, 8), 127);
        assert_eq!(sign_extend(0x8000, 16), -32768);
    }

    #[test]
    fn scale_matches_bytefield_hex_string_limit() {
        // An `A_BYTEFIELD` TEXTTABLE carries coded values as bare hex strings.
        let on: CompuScale = serde_json::from_value(serde_json::json!({
            "lower_limit": "FFFFFF", "upper_limit": "FFFFFF", "long_name": "ON"
        }))
        .unwrap();
        assert!(scale_matches(&on, 0xFF_FFFF));
        assert!(!scale_matches(&on, 0));

        let off: CompuScale = serde_json::from_value(serde_json::json!({
            "lower_limit": "000000", "upper_limit": "000000", "long_name": "OFF"
        }))
        .unwrap();
        assert!(scale_matches(&off, 0));
        assert!(!scale_matches(&off, 0xFF_FFFF));
    }
}
