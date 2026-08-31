//! DOP decoder: turn a raw UDS response payload into a structured set of
//! `(parameter display name, decoded value)` rows according to a [`DidDef`].
//!
//! The decoder is intentionally tolerant — diagnostic database entries
//! occasionally contain quirks (bit_position only inside a byte_position,
//! end-of-PDU repeating fields, etc.).  We always return *something* and
//! flag truly broken decodes with [`DecodedValue::Error`] so the GUI can
//! show partial data.

use crate::model::{CompuScale, Dop, LeafDop, Parameter, Structure};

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
pub fn decode_did(def: &crate::model::DidDef, data: &[u8]) -> Vec<DecodedRow> {
    let mut out = Vec::new();
    decode_structure(
        &def.structure,
        data,
        /*depth*/ 0,
        /*path_prefix*/ "",
        &mut out,
    );
    out
}

/// Decode a stand-alone structure (useful for Adapts / Coding records and
/// Basic-Settings / Output-Test payloads).
pub fn decode_structure_into(structure: &Structure, data: &[u8]) -> Vec<DecodedRow> {
    let mut out = Vec::new();
    decode_structure(structure, data, 0, "", &mut out);
    out
}

/// Decide whether a decoded routine result indicates the routine has
/// reached a terminal state.  Heuristic: scan every decoded enum label for
/// keywords from the standard "Routine Status" / "Routine Results" tables.
pub fn is_terminal_result(rows: &[DecodedRow]) -> bool {
    const TERMINAL_KEYWORDS: [&str; 6] = [
        "completed",
        "aborted",
        "stopped",
        "finished",
        "not active",
        "inactive",
    ];
    rows.iter().any(|r| {
        let DecodedValue::Enum { label, .. } = &r.value else {
            return false;
        };
        let label = label.to_ascii_lowercase();
        TERMINAL_KEYWORDS.iter().any(|kw| label.contains(kw))
    })
}

// ─── Internals ──────────────────────────────────────────────────────────────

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
            let elem_size = structure.byte_size.unwrap_or(0) as usize;
            if elem_size == 0 {
                // Single-shot decode of remainder.
                if start < data.len() {
                    decode_structure(structure, &data[start..], depth + 1, &path, out);
                }
            } else {
                let mut off = start;
                let mut i = 0usize;
                while off + elem_size <= data.len() {
                    let slice = &data[off..off + elem_size];
                    let p = format!("{path}[{i}]");
                    decode_structure(structure, slice, depth + 1, &p, out);
                    off += elem_size;
                    i += 1;
                }
            }
        }
        Dop::StaticField {
            fixed_number_of_items,
            item_byte_size,
            ..
        } => {
            let Some(structure) = dop.child_structure() else {
                out.push(marker_row(
                    depth,
                    path.clone(),
                    name.clone(),
                    DecodedValue::Error("STATIC-FIELD without structure".into()),
                    byte_pos * 8,
                ));
                return;
            };
            out.push(marker_row(
                depth,
                path.clone(),
                name.clone(),
                DecodedValue::Text("(static field)".into()),
                byte_pos * 8,
            ));
            let elem_size = item_byte_size.or(structure.byte_size).unwrap_or(0) as usize;
            let count = fixed_number_of_items.unwrap_or(0) as usize;
            let mut off = byte_pos as usize;
            for i in 0..count {
                if elem_size == 0 || off + elem_size > data.len() {
                    break;
                }
                let p = format!("{path}[{i}]");
                decode_structure(structure, &data[off..off + elem_size], depth + 1, &p, out);
                off += elem_size;
            }
        }
        Dop::DynamicLengthField { .. } | Dop::DynamicEndmarkerField { .. } => {
            // Both decode the same way: read fixed-size items repeatedly
            // until we run out of data.  DYNAMIC-ENDMARKER-FIELD would
            // ideally honour its termination_value, but that's rare in
            // VW MWBs and we'd need request-context to know which byte
            // pattern terminates the stream.
            let Some(structure) = dop.child_structure() else {
                out.push(marker_row(
                    depth,
                    path.clone(),
                    name.clone(),
                    DecodedValue::Error("dynamic field without structure".into()),
                    byte_pos * 8,
                ));
                return;
            };
            out.push(marker_row(
                depth,
                path.clone(),
                name.clone(),
                DecodedValue::Text("(dynamic field)".into()),
                byte_pos * 8,
            ));
            let elem_size = match dop {
                Dop::DynamicLengthField { item_byte_size, .. } => *item_byte_size,
                _ => None,
            }
            .or(structure.byte_size)
            .unwrap_or(0) as usize;
            let mut off = byte_pos as usize;
            let mut i = 0usize;
            while elem_size > 0 && off + elem_size <= data.len() {
                let p = format!("{path}[{i}]");
                decode_structure(structure, &data[off..off + elem_size], depth + 1, &p, out);
                off += elem_size;
                i += 1;
                if i > 256 {
                    break;
                } // safety
            }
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

fn mux_case_matches(c: &crate::model::MuxCase, key: i64) -> bool {
    let lo = c.lower_limit.as_deref().and_then(serde_value_as_i64);
    let hi = c.upper_limit.as_deref().and_then(serde_value_as_i64);
    match (lo, hi) {
        (Some(l), Some(h)) => key >= l && key <= h,
        (Some(l), None) => key == l,
        (None, Some(h)) => key == h,
        _ => false,
    }
}

fn serde_value_as_i64(v: &serde_json::Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_u64().map(|u| u as i64))
        .or_else(|| v.as_f64().map(|f| f as i64))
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
            // A non-text leaf with no fixed bit_length is a variable-length
            // A_BYTEFIELD / MIN-MAX-LENGTH-TYPE blob (e.g. the "VW Coding
            // Value" record).  Decode the bytes from byte_pos as a raw blob
            // rather than failing the whole row.
            let start = byte_pos as usize;
            return DecodedValue::Bytes(data.get(start..).unwrap_or(&[]).to_vec());
        }
    };

    // Extract the raw integer.
    let raw = match extract_bits(data, byte_pos, bit_pos, bit_length, dop.is_big_endian()) {
        Ok(v) => v,
        Err(e) => return DecodedValue::Error(e),
    };

    // Apply bit_mask if present (already implicit in extract_bits for narrow
    // fields, but MCD sometimes specifies a mask wider than bit_length —
    // honour it for safety).
    let raw = if let Some(mask_hex) = dop.bit_mask.as_deref() {
        let mut mask: u64 = 0;
        for ch in mask_hex.chars().filter(|c| !c.is_whitespace()) {
            mask = (mask << 4) | (ch.to_digit(16).unwrap_or(0) as u64);
        }
        if mask != 0 {
            raw & mask
        } else {
            raw
        }
    } else {
        raw
    };

    let signed = dop.coded_base_data_type == "A_INT32" || dop.encoding.as_deref() == Some("2C");
    let int_val = if signed {
        sign_extend(raw, bit_length)
    } else {
        raw as i64
    };

    apply_compu(dop, int_val, raw)
}

fn apply_compu(dop: &LeafDop, signed: i64, raw: u64) -> DecodedValue {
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
            // Fall through if formula unparseable.
            if signed < 0 {
                DecodedValue::Int(signed)
            } else {
                DecodedValue::UInt(raw)
            }
        }
        _ => {
            // IDENTICAL or unknown — return as-is.
            if dop.coded_base_data_type == "A_INT32" {
                DecodedValue::Int(signed)
            } else {
                DecodedValue::UInt(raw)
            }
        }
    }
}

fn scale_matches(scale: &CompuScale, v: i64) -> bool {
    let lo = scale_limit_i64(&scale.lower_limit);
    let hi = scale_limit_i64(&scale.upper_limit);
    match (lo, hi) {
        (Some(l), Some(h)) => v >= l && v <= h,
        (Some(l), None) => v == l,
        (None, Some(h)) => v == h,
        _ => false,
    }
}

/// A TEXTTABLE `compu_scale` limit as an `i64`.
///
/// A numeric coded value arrives as a JSON number.  An `A_BYTEFIELD` coded
/// value — e.g. the 24-bit "VW Common Control State" TEXTTABLE whose options
/// are `"000000"` / `"FFFFFF"` — is emitted by the extractor's `bytes_hex` as
/// a separator-free hex *string*; parse that as a big-endian integer so it
/// compares against the value `extract_bits` decoded.
fn scale_limit_i64(v: &serde_json::Value) -> Option<i64> {
    if let Some(i) = v.as_i64() {
        return Some(i);
    }
    if let Some(u) = v.as_u64() {
        return Some(u as i64);
    }
    let s = v.as_str()?.trim();
    let hex = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    u64::from_str_radix(hex, 16).ok().map(|u| u as i64)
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

fn extract_bits(
    data: &[u8],
    byte_pos: u32,
    bit_pos: u32,
    bit_length: u32,
    big_endian: bool,
) -> Result<u64, String> {
    if bit_length == 0 || bit_length > 64 {
        return Err(format!("invalid bit_length {bit_length}"));
    }
    // Determine the inclusive byte range we need.
    let byte_start = byte_pos as usize;
    let total_bits = bit_pos as usize + bit_length as usize;
    let byte_end = byte_start + total_bits.div_ceil(8); // exclusive
    if byte_end > data.len() {
        return Err(format!(
            "out of range: need bytes {byte_start}..{byte_end}, payload is {}",
            data.len()
        ));
    }
    let slice = &data[byte_start..byte_end];
    let raw = if big_endian {
        let mut acc: u64 = 0;
        for &b in slice {
            acc = (acc << 8) | (b as u64);
        }
        acc
    } else {
        let mut acc: u64 = 0;
        for &b in slice.iter().rev() {
            acc = (acc << 8) | (b as u64);
        }
        acc
    };
    // `bit_pos` is the LSB offset within the assembled raw value — that's
    // how the MWB dumps use it for sub-byte fields (verified against the
    // bit_mask values: a 1-bit field at bit_pos=4 with mask=0x01 means
    // "bit 4, LSB-first").  Byte-aligned fields always have bit_pos=0.
    let shift = bit_pos as usize;
    let mask = if bit_length == 64 {
        u64::MAX
    } else {
        (1u64 << bit_length) - 1
    };
    Ok((raw >> shift) & mask)
}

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
    fn extract_byte_aligned_be() {
        // bytes: [0xDE, 0xAD, 0xBE, 0xEF]; read u16 @ byte 1
        let v = extract_bits(&[0xDE, 0xAD, 0xBE, 0xEF], 1, 0, 16, true).unwrap();
        assert_eq!(v, 0xADBE);
    }

    #[test]
    fn extract_byte_aligned_le() {
        let v = extract_bits(&[0xDE, 0xAD, 0xBE, 0xEF], 1, 0, 16, false).unwrap();
        assert_eq!(v, 0xBEAD);
    }

    #[test]
    fn extract_subbyte() {
        // Byte 0 = 0b1010_1100, take 4 bits starting at LSB → 0b1100 = 0xC.
        let v = extract_bits(&[0b1010_1100], 0, 0, 4, true).unwrap();
        assert_eq!(v, 0xC);
        // Take bits [3..7) → 0b0101 = 0x5.
        let v = extract_bits(&[0b1010_1100], 0, 4, 4, true).unwrap();
        assert_eq!(v, 0xA);
    }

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
        // An `A_BYTEFIELD` TEXTTABLE (the 24-bit "VW Common Control State")
        // carries its coded values as separator-free hex *strings*, not JSON
        // numbers — `scale_matches` must still match the decoded integer.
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

    #[test]
    fn terminal_result_detection() {
        let row = |label: &str| DecodedRow {
            depth: 0,
            path: "x".into(),
            name: "Routine Status".into(),
            value: DecodedValue::Enum {
                code: 0,
                label: label.into(),
            },
            unit: None,
            bit_offset: 0,
            bit_length: None,
        };
        assert!(is_terminal_result(&[row("Routine completed correctly")]));
        assert!(is_terminal_result(&[row("Routine ABORTED")]));
        assert!(!is_terminal_result(&[row("Routine Active")]));
        // Non-enum rows never signal a terminal state.
        assert!(!is_terminal_result(&[DecodedRow {
            depth: 0,
            path: "x".into(),
            name: "n".into(),
            value: DecodedValue::UInt(3),
            unit: None,
            bit_offset: 0,
            bit_length: None,
        }]));
    }
}
