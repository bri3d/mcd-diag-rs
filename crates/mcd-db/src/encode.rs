//! Encoder: pack user-entered values back into a UDS request payload.
//!
//! The inverse of [`crate::codec`].  Adaptation writes (UDS 0x2E), VW
//! Coding writes, Basic-Settings routine option-records, and Output-Test
//! IO-control-data records are all [`Structure`] trees of `VALUE` /
//! `PHYS-CONST` / `CODED-CONST` / `RESERVED` parameters, so a single
//! encoder serves all of them:
//!
//! * [`value_input_for`] classifies each `VALUE` parameter into the kind of
//!   input widget it needs — a TEXTTABLE choice, a number, or raw hex.
//! * [`encode_option_record`] packs a map of user inputs back into bytes.
//! * [`prefill_inputs`] seeds those inputs from a freshly-read record so the
//!   user edits live values in place rather than re-typing every field.

use std::collections::BTreeMap;

use crate::model::{Dop, LeafDop, Parameter, Structure};

// ─── Parameter-kind normalisation ───────────────────────────────────────────

/// A parameter's `parameter_type` with `_`/`-` separators normalised to `-`.
///
/// The extractor spells these hyphenated (`PHYS-CONST`, `CODED-CONST`);
/// normalising here keeps the encoder tolerant of any stray underscore form.
/// The MCD type enum never uses a meaningful underscore, so the substitution
/// is always safe.
fn param_kind(p: &Parameter) -> Option<String> {
    p.parameter_type.as_deref().map(|s| s.replace('_', "-"))
}

// ─── Option-record encoding ─────────────────────────────────────────────────

/// Eligibility check + encoded option record for a request structure.
///
/// Returns `Ok(None)` for structures with no parameters (the caller sends
/// no option record at all).  Returns `Ok(Some(bytes))` when every
/// parameter could be encoded — `CODED-CONST` / `RESERVED` from the
/// database, `VALUE` from the matching entry in `inputs` (keyed by the
/// parameter's index within `structure.parameters`).  Returns `Err(reason)`
/// when a `VALUE` parameter is still missing or invalid, or the structure
/// uses a parameter kind we can't encode.
pub fn encode_option_record(
    structure: &Structure,
    inputs: &BTreeMap<usize, String>,
) -> Result<Option<Vec<u8>>, String> {
    if structure.parameters.is_empty() {
        return Ok(None);
    }
    // First check eligibility — every parameter must be a kind we encode.
    // LENGTH-KEY is allowed: its value is computed from the encoded length of
    // the sibling PARAM-LENGTH-INFO-TYPE VALUE that references it by
    // `length_key_short_name`, not entered by the user. See the second pass
    // below.
    for p in &structure.parameters {
        match param_kind(p).as_deref() {
            Some("CODED-CONST") | Some("RESERVED") | Some("VALUE") | Some("PHYS-CONST")
            | Some("LENGTH-KEY") => {}
            Some(other) => {
                return Err(format!(
                    "parameter '{}' has unsupported type {other}",
                    p.display_name().unwrap_or("?")
                ))
            }
            None => {
                return Err(format!(
                    "parameter '{}' has no parameter_type",
                    p.display_name().unwrap_or("?")
                ))
            }
        }
    }
    // Compute required buffer size — explicit byte_size if available, else
    // derived from the highest fixed-width parameter end-byte.  A
    // variable-length VALUE parameter grows the buffer as it is encoded.
    let mut size = structure.byte_size.unwrap_or(0) as usize;
    for p in &structure.parameters {
        if let Some(end) = parameter_end_byte(p) {
            size = size.max(end);
        }
    }
    let mut buf = vec![0u8; size];
    // PARAM-LENGTH-INFO-TYPE VALUEs are placed sequentially after the static
    // prefix. `dynamic_cursor` tracks the next byte they should occupy;
    // `dynamic_lengths` records each one's encoded byte length keyed by its
    // paired LENGTH-KEY's short_name, so the second pass can fill the
    // LENGTH-KEY field with the right value.
    let mut dynamic_cursor: Option<usize> = None;
    let mut dynamic_lengths: BTreeMap<String, u64> = BTreeMap::new();
    let has_length_key = structure
        .parameters
        .iter()
        .any(|p| param_kind(p).as_deref() == Some("LENGTH-KEY"));

    for (idx, p) in structure.parameters.iter().enumerate() {
        match param_kind(p).as_deref() {
            Some("RESERVED") => {} // already zero-padded
            // Deferred — written in the second pass once dynamic VALUE
            // lengths are known.
            Some("LENGTH-KEY") => {}
            Some("CODED-CONST") => {
                let value = p.const_scalar().ok_or_else(|| {
                    format!(
                        "CODED-CONST '{}' has no constant value",
                        p.display_name().unwrap_or("?")
                    )
                })?;
                let raw = json_value_as_u64(value).ok_or_else(|| {
                    format!(
                        "CODED-CONST '{}' constant is not numeric",
                        p.display_name().unwrap_or("?")
                    )
                })?;
                write_param(&mut buf, p, raw)?;
            }
            // `PHYS-CONST` carries a fixed default but is user-editable in
            // Output Tests — encode identically to `VALUE`.
            Some("VALUE") | Some("PHYS-CONST") => {
                if is_param_length_info(p) {
                    encode_dynamic_value(
                        &mut buf,
                        p,
                        idx,
                        inputs,
                        &mut dynamic_cursor,
                        &mut dynamic_lengths,
                    )?;
                } else {
                    encode_value_param(&mut buf, p, idx, inputs)?;
                }
            }
            _ => unreachable!("eligibility loop above rejects every other type"),
        }
    }

    // Second pass: fill each LENGTH-KEY with the encoded byte length of the
    // sibling parameter it identifies. An orphan LENGTH-KEY (no paired
    // PARAM-LENGTH-INFO-TYPE VALUE) gets 0, which is what an empty payload
    // would say.
    if has_length_key {
        for p in &structure.parameters {
            if param_kind(p).as_deref() != Some("LENGTH-KEY") {
                continue;
            }
            let short = p.short_name.as_deref().ok_or_else(|| {
                format!(
                    "LENGTH-KEY '{}' has no short_name",
                    p.display_name().unwrap_or("?")
                )
            })?;
            let length = dynamic_lengths.get(short).copied().unwrap_or(0);
            write_param(&mut buf, p, length)?;
        }
    }

    Ok(Some(buf))
}

/// True when this parameter's DOP is `PARAM-LENGTH-INFO-TYPE` — a
/// variable-length value whose byte length is supplied by a sibling
/// LENGTH-KEY parameter.
fn is_param_length_info(p: &Parameter) -> bool {
    matches!(&p.dop, Some(Dop::Leaf(l)) if l.diag_coded_type == "PARAM-LENGTH-INFO-TYPE")
}

/// Encode a PARAM-LENGTH-INFO-TYPE VALUE: parse the user's hex input as
/// bytes, place them at the running dynamic cursor (or the parameter's
/// `byte_position` if that is further along), and record the byte length for
/// the LENGTH-KEY pass. An empty input encodes as zero bytes.
fn encode_dynamic_value(
    buf: &mut Vec<u8>,
    p: &Parameter,
    idx: usize,
    inputs: &BTreeMap<usize, String>,
    cursor: &mut Option<usize>,
    dynamic_lengths: &mut BTreeMap<String, u64>,
) -> Result<(), String> {
    let name = p.display_name().unwrap_or("?");
    let raw_input = inputs.get(&idx).map(String::as_str).unwrap_or("").trim();
    let bytes = if raw_input.is_empty() {
        Vec::new()
    } else {
        parse_hex(raw_input).map_err(|e| format!("'{name}': {e}"))?
    };
    let bp = p.byte_position.unwrap_or(0) as usize;
    let start = cursor.unwrap_or(buf.len()).max(bp);
    let end = start + bytes.len();
    if buf.len() < end {
        buf.resize(end, 0);
    }
    buf[start..end].copy_from_slice(&bytes);
    *cursor = Some(end);
    // Pair this value's byte length with its LENGTH-KEY (if the DOP names one).
    if let Some(Dop::Leaf(leaf)) = &p.dop {
        if let Some(key_short) = &leaf.length_key_short_name {
            dynamic_lengths.insert(key_short.clone(), bytes.len() as u64);
        }
    }
    Ok(())
}

/// The kind of input widget a `VALUE` request parameter needs.
#[derive(Debug, Clone)]
pub enum ValueInput {
    /// `TEXTTABLE` — the user picks one of these labelled options.
    Choice(Vec<String>),
    /// A numeric scalar.  `unit`, when present, is the display unit.
    Number { unit: Option<String> },
    /// A variable-length byte field — entered as a hex string.
    Hex,
}

/// Classify a request parameter for the GUI.  Returns `Some` for `VALUE`
/// and `PHYS-CONST` parameters — the ones the user can edit; `None` for
/// `CODED-CONST` / `RESERVED` / unknown parameters the encoder fills in
/// without asking.
pub fn value_input_for(p: &Parameter) -> Option<ValueInput> {
    if !matches!(param_kind(p).as_deref(), Some("VALUE") | Some("PHYS-CONST")) {
        return None;
    }
    let leaf = match &p.dop {
        Some(Dop::Leaf(l)) => l,
        // No leaf DOP (MUX / structure / …) — fall back to raw hex entry.
        _ => return Some(ValueInput::Hex),
    };
    // No fixed bit length → MIN-MAX-LENGTH byte field → hex entry.
    // `max_length == 0` is MCD's empty-bytefield placeholder — nothing to
    // edit, encoder packs it as zero bytes. See `is_optional_var_length`.
    if leaf.bit_length.is_none() {
        if leaf.max_length == Some(0) {
            return None;
        }
        return Some(ValueInput::Hex);
    }
    if leaf.compu_category == "TEXTTABLE" {
        let options: Vec<String> = texttable_options(leaf)
            .into_iter()
            .map(|(label, _)| label)
            .collect();
        if !options.is_empty() {
            return Some(ValueInput::Choice(options));
        }
    }
    let unit = leaf
        .units
        .as_ref()
        .and_then(|u| u.label())
        .map(str::to_string);
    Some(ValueInput::Number { unit })
}

/// A MIN-MAX-LENGTH parameter where `min_length` is 0 (or unset) — a blank
/// input encodes as zero bytes rather than erroring, so Basic-Settings
/// routines whose only request parameter is empty can start without input.
fn is_optional_var_length(p: &Parameter) -> bool {
    match &p.dop {
        Some(Dop::Leaf(l)) => {
            l.bit_length.is_none()
                && l.diag_coded_type == "MIN-MAX-LENGTH-TYPE"
                && l.min_length.unwrap_or(0) == 0
        }
        _ => false,
    }
}

/// Encode one `VALUE` parameter into `buf` from the user's input.
fn encode_value_param(
    buf: &mut Vec<u8>,
    p: &Parameter,
    idx: usize,
    inputs: &BTreeMap<usize, String>,
) -> Result<(), String> {
    let name = p.display_name().unwrap_or("?");
    let input = match inputs.get(&idx).map(|s| s.trim()).filter(|s| !s.is_empty()) {
        Some(s) => s,
        // A blank input is an error only for a field that *must* carry bytes;
        // an optional / empty variable-length field simply contributes none.
        None => {
            return if is_optional_var_length(p) {
                Ok(())
            } else {
                Err(format!("'{name}' needs a value"))
            };
        }
    };
    match value_input_for(p).ok_or_else(|| format!("'{name}' is not an editable parameter"))? {
        ValueInput::Choice(_) => {
            let leaf = leaf_of(p)?;
            let coded = texttable_options(leaf)
                .into_iter()
                .find(|(label, _)| label == input)
                .map(|(_, coded)| coded)
                .ok_or_else(|| format!("'{name}': '{input}' is not a valid option"))?;
            write_param(buf, p, coded)
        }
        ValueInput::Number { .. } => {
            let leaf = leaf_of(p)?;
            let coded = encode_number(leaf, input).map_err(|e| format!("'{name}': {e}"))?;
            write_param(buf, p, coded)
        }
        ValueInput::Hex => {
            let bytes = parse_hex(input).map_err(|e| format!("'{name}': {e}"))?;
            let start = p.byte_position.unwrap_or(0) as usize;
            let end = start + bytes.len();
            if buf.len() < end {
                buf.resize(end, 0);
            }
            buf[start..end].copy_from_slice(&bytes);
            Ok(())
        }
    }
}

fn leaf_of(p: &Parameter) -> Result<&LeafDop, String> {
    match &p.dop {
        Some(Dop::Leaf(l)) => Ok(l),
        _ => Err("parameter has no leaf DOP".into()),
    }
}

/// `(label, coded value)` pairs for a `TEXTTABLE` leaf, in dump order.
/// Scales whose coded value isn't a plain integer are skipped.
fn texttable_options(leaf: &LeafDop) -> Vec<(String, u64)> {
    leaf.compu_scales
        .iter()
        .filter_map(|s| {
            let coded = json_value_as_u64(&s.lower_limit)?;
            // Must match `codec`'s label exactly: the GUI seeds a dropdown
            // from a decoded read, so a label mismatch would leave the
            // pick-list with no selection.
            let label = s
                .display_name()
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("0x{coded:X}"));
            Some((label, coded))
        })
        .collect()
}

/// Turn a user-entered number into the coded integer to pack into the field.
///
/// A `LINEAR` DOP that carries a formula is treated as a physical value and
/// run back through the inverse formula.  Everything else (`IDENTICAL`, or
/// `LINEAR` without a usable formula) is entered as the coded value
/// directly, in decimal or `0x`-hex.
fn encode_number(leaf: &LeafDop, input: &str) -> Result<u64, String> {
    if leaf.compu_category == "LINEAR" {
        if let Some(scale) = leaf.compu_scale.as_ref() {
            let physical: f64 = input
                .parse()
                .map_err(|_| format!("'{input}' is not a number"))?;
            let coded = crate::codec::invert_linear_formula(&scale.formula, physical)
                .ok_or_else(|| format!("cannot invert formula '{}'", scale.formula))?;
            return Ok(coded.round() as i64 as u64);
        }
    }
    parse_int(input).ok_or_else(|| format!("'{input}' is not an integer"))
}

/// Parse a decimal or `0x`-prefixed integer, allowing a leading `-` sign.
/// A negative value is returned as its two's-complement bit pattern so
/// [`write_param`] can mask it down to a signed field of any width.
fn parse_int(s: &str) -> Option<u64> {
    let s = s.trim();
    let (neg, body) = match s.strip_prefix('-') {
        Some(rest) => (true, rest.trim_start()),
        None => (false, s),
    };
    let magnitude = match body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok()?,
        None => body.parse::<u64>().ok()?,
    };
    Some(if neg {
        (magnitude as i64).wrapping_neg() as u64
    } else {
        magnitude
    })
}

/// Parse a hex byte string (`"01 A0"`, `"0x01A0"`, `"01a0"`) into bytes.
pub fn parse_hex(s: &str) -> Result<Vec<u8>, String> {
    let cleaned: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    let digits = cleaned
        .strip_prefix("0x")
        .or_else(|| cleaned.strip_prefix("0X"))
        .unwrap_or(&cleaned);
    if digits.is_empty() {
        return Err("empty hex input".into());
    }
    if !digits.len().is_multiple_of(2) {
        return Err("hex needs an even number of digits".into());
    }
    (0..digits.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&digits[i..i + 2], 16)
                .map_err(|_| format!("invalid hex byte '{}'", &digits[i..i + 2]))
        })
        .collect()
}

/// The exclusive end byte a fixed-width leaf parameter occupies, used to
/// size the encode buffer.  `None` for non-leaf or variable-length fields.
fn parameter_end_byte(p: &Parameter) -> Option<usize> {
    let bp = p.byte_position? as usize;
    let bits = match &p.dop {
        Some(Dop::Leaf(l)) => l.bit_length?,
        _ => return None,
    };
    let total = p.bit_position as usize + bits as usize;
    Some(bp + total.div_ceil(8))
}

/// Coerce a JSON scalar (a number, or a hex string) to `u64` — `CODED-CONST`
/// constants and TEXTTABLE coded values arrive either way depending on the
/// coded base type.
///
/// A numeric coded value (`A_UINT32` etc.) is a JSON number.  A byte-field
/// coded value (`A_BYTEFIELD` — e.g. the 24-bit "VW Common Control State"
/// TEXTTABLE, whose options are `"000000"` / `"FFFFFF"`) is emitted by the
/// extractor's `bytes_hex` as a separator-free hex *string*.  Every string
/// that reaches here is therefore hex — parse it as such (a bare `"FFFFFF"`
/// is not a decimal number, so the old decimal fallback silently dropped it).
fn json_value_as_u64(v: &serde_json::Value) -> Option<u64> {
    if let Some(n) = v.as_u64() {
        return Some(n);
    }
    if let Some(i) = v.as_i64() {
        return Some(i as u64);
    }
    if let Some(s) = v.as_str() {
        let s: &str = s.trim();
        let hex = s
            .strip_prefix("0x")
            .or_else(|| s.strip_prefix("0X"))
            .unwrap_or(s);
        return u64::from_str_radix(hex, 16).ok();
    }
    None
}

/// Pack `value` into `buf` at the parameter's byte/bit position.
fn write_param(buf: &mut [u8], p: &Parameter, value: u64) -> Result<(), String> {
    let byte_pos = p.byte_position.unwrap_or(0) as usize;
    let leaf = match &p.dop {
        Some(Dop::Leaf(l)) => l,
        _ => return Err("parameter has no leaf DOP".into()),
    };
    let bits = leaf.bit_length.ok_or("missing bit_length")? as usize;
    let total = p.bit_position as usize + bits;
    let nbytes = total.div_ceil(8);
    if byte_pos + nbytes > buf.len() {
        return Err(format!("CODED-CONST overruns buffer @ byte {byte_pos}"));
    }
    let mask = if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    };
    let v = (value & mask) << p.bit_position as usize;
    let be = leaf.is_big_endian();
    let region = &mut buf[byte_pos..byte_pos + nbytes];
    // OR into existing bytes — RESERVED bits inside the region stay zero.
    for (i, byte) in region.iter_mut().enumerate() {
        let shift = if be { (nbytes - 1 - i) * 8 } else { i * 8 };
        *byte |= ((v >> shift) & 0xFF) as u8;
    }
    Ok(())
}

// ─── Pre-fill (read → edit fields) ──────────────────────────────────────────

/// Pre-fill the edit fields for a record from the bytes just read, so the
/// user adjusts existing values instead of re-typing every field.  Keyed by
/// the parameter's index within `structure.parameters`; non-`VALUE`
/// parameters are omitted.
pub fn prefill_inputs(structure: &Structure, raw: &[u8]) -> BTreeMap<usize, String> {
    let mut map = BTreeMap::new();
    for (idx, p) in structure.parameters.iter().enumerate() {
        if let Some(s) = prefill_value(p, raw) {
            map.insert(idx, s);
        }
    }
    map
}

/// Pre-fill edit fields from each editable parameter's database default.
///
/// Used for fresh-send requests (Output Tests, Basic-Settings) that are never
/// read back first. A single-option TEXTTABLE with no `default_value` is also
/// seeded with that lone option — leaving it blank would block the request
/// for no reason. Non-editable parameters and those with neither a default
/// nor a unique choice are omitted.
pub fn prefill_defaults(structure: &Structure) -> BTreeMap<usize, String> {
    let mut map = BTreeMap::new();
    for (idx, p) in structure.parameters.iter().enumerate() {
        let Some(input) = value_input_for(p) else {
            continue;
        };
        if let Some(default) = p.fixed_or_default() {
            let seed = match default {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::Bool(b) => b.to_string(),
                _ => continue,
            };
            map.insert(idx, seed);
            continue;
        }
        // No database default — but a single-option TEXTTABLE has only one
        // valid choice, so pre-select it.
        if let ValueInput::Choice(mut options) = input {
            if options.len() == 1 {
                map.insert(idx, options.remove(0));
            }
        }
    }
    map
}

/// The input-field string for one `VALUE` parameter given the raw read
/// bytes.  Returns `None` for non-`VALUE` parameters.
fn prefill_value(p: &Parameter, raw: &[u8]) -> Option<String> {
    match value_input_for(p)? {
        ValueInput::Choice(_) => {
            let leaf = leaf_of(p).ok()?;
            let coded = read_param(raw, p)?;
            // Show the matching option label; fall back to the raw number
            // when the read value isn't one of the catalogued options.
            let label = texttable_options(leaf)
                .into_iter()
                .find(|(_, c)| *c == coded)
                .map(|(label, _)| label)
                .unwrap_or_else(|| coded.to_string());
            Some(label)
        }
        ValueInput::Number { .. } => {
            let leaf = leaf_of(p).ok()?;
            let coded = read_param(raw, p)?;
            // A LINEAR formula displays the physical value; everything else
            // shows the coded integer directly — which is what the encoder
            // expects to receive back.
            if leaf.compu_category == "LINEAR" {
                if let Some(scale) = leaf.compu_scale.as_ref() {
                    if let Some(phys) =
                        crate::codec::apply_linear_formula(&scale.formula, coded as f64)
                    {
                        return Some(phys.to_string());
                    }
                }
            }
            Some(coded.to_string())
        }
        ValueInput::Hex => {
            let start = p.byte_position.unwrap_or(0) as usize;
            if start >= raw.len() {
                return Some(String::new());
            }
            Some(hex_string(&raw[start..]))
        }
    }
}

/// Extract the coded integer a fixed-width leaf parameter currently holds —
/// the inverse of [`write_param`].  Returns `None` for non-leaf or
/// variable-length parameters, or when `buf` is too short.
fn read_param(buf: &[u8], p: &Parameter) -> Option<u64> {
    let byte_pos = p.byte_position? as usize;
    let leaf = match &p.dop {
        Some(Dop::Leaf(l)) => l,
        _ => return None,
    };
    let bits = leaf.bit_length? as usize;
    if bits == 0 {
        return None;
    }
    let nbytes = (p.bit_position as usize + bits).div_ceil(8);
    if byte_pos + nbytes > buf.len() {
        return None;
    }
    let region = &buf[byte_pos..byte_pos + nbytes];
    let raw = if leaf.is_big_endian() {
        region.iter().fold(0u64, |acc, &b| (acc << 8) | b as u64)
    } else {
        region
            .iter()
            .rev()
            .fold(0u64, |acc, &b| (acc << 8) | b as u64)
    };
    let mask = if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    };
    Some((raw >> p.bit_position) & mask)
}

/// Space-separated uppercase hex (`[0xDE, 0xAD] → "DE AD"`) — the edit-box
/// form for a hex `VALUE` field; [`parse_hex`] accepts this shape back.
fn hex_string(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

// ─── Tests ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Structure;

    #[test]
    fn encode_coded_const_24bit_be() {
        // Single CODED-CONST parameter of bit_length 24, big-endian,
        // constant 0x400000 → [0x40, 0x00, 0x00].
        let json = serde_json::json!({
            "long_name": "opt",
            "byte_size": 3,
            "parameters": [{
                "long_name": "opt",
                "byte_position": 0,
                "bit_position": 0,
                "parameter_type": "CODED-CONST",
                "constant": { "data_type": "A_UINT32", "value": 0x400000u32 },
                "dop": {
                    "type": "DOP",
                    "coded_base_data_type": "A-UINT32",
                    "diag_coded_type": "STANDARD-LENGTH-TYPE",
                    "bit_length": 24,
                    "encoding": "NONE",
                    "endianness": "big",
                    "physical_base_data_type": "A-UINT32",
                    "compu_category": "IDENTICAL"
                }
            }]
        });
        let s: Structure = serde_json::from_value(json).unwrap();
        let encoded = encode_option_record(&s, &BTreeMap::new()).unwrap().unwrap();
        assert_eq!(encoded, vec![0x40, 0x00, 0x00]);
    }

    #[test]
    fn encode_no_request_means_no_option() {
        let s = Structure {
            long_name: None,
            description: None,
            byte_size: Some(0),
            parameters: vec![],
        };
        assert_eq!(encode_option_record(&s, &BTreeMap::new()).unwrap(), None);
    }

    /// A single 8-bit IDENTICAL `VALUE` parameter — needs a user input.
    fn value_param_structure() -> Structure {
        let json = serde_json::json!({
            "long_name": "needs_input",
            "byte_size": 1,
            "parameters": [{
                "long_name": "x",
                "byte_position": 0,
                "bit_position": 0,
                "parameter_type": "VALUE",
                "dop": {
                    "type": "DOP",
                    "coded_base_data_type": "A-UINT32",
                    "diag_coded_type": "STANDARD-LENGTH-TYPE",
                    "bit_length": 8,
                    "encoding": "NONE",
                    "endianness": "big",
                    "physical_base_data_type": "A-UINT32",
                    "compu_category": "IDENTICAL"
                }
            }]
        });
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn encode_value_param_needs_input() {
        // No input supplied → the encoder reports the missing value
        // instead of producing bytes.
        let s = value_param_structure();
        assert!(encode_option_record(&s, &BTreeMap::new()).is_err());
    }

    #[test]
    fn encode_value_param_with_input() {
        let s = value_param_structure();
        let inputs = BTreeMap::from([(0usize, "0x2A".to_string())]);
        let encoded = encode_option_record(&s, &inputs).unwrap().unwrap();
        assert_eq!(encoded, vec![0x2A]);
    }

    #[test]
    fn encode_texttable_value_picks_coded() {
        // A TEXTTABLE VALUE parameter: the user picks a label, the encoder
        // packs the matching `lower_limit` coded value.
        let json = serde_json::json!({
            "long_name": "tt",
            "byte_size": 1,
            "parameters": [{
                "long_name": "mode",
                "byte_position": 0,
                "bit_position": 0,
                "parameter_type": "VALUE",
                "dop": {
                    "type": "DOP",
                    "coded_base_data_type": "A-UINT32",
                    "diag_coded_type": "STANDARD-LENGTH-TYPE",
                    "bit_length": 8,
                    "endianness": "big",
                    "physical_base_data_type": "A-UNICODE2STRING",
                    "compu_category": "TEXTTABLE",
                    "compu_scales": [
                        { "lower_limit": 161, "upper_limit": 161, "long_name": "Entry 1" },
                        { "lower_limit": 162, "upper_limit": 162, "long_name": "Entry 2" }
                    ]
                }
            }]
        });
        let s: Structure = serde_json::from_value(json).unwrap();
        let inputs = BTreeMap::from([(0usize, "Entry 2".to_string())]);
        let encoded = encode_option_record(&s, &inputs).unwrap().unwrap();
        assert_eq!(encoded, vec![162]);
        // An input that isn't one of the offered options is rejected.
        let bad = BTreeMap::from([(0usize, "Entry 9".to_string())]);
        assert!(encode_option_record(&s, &bad).is_err());
    }

    #[test]
    fn encode_bytefield_texttable_offers_every_option() {
        // The 24-bit "VW Common Control State" Output-Test shape: an
        // `A_BYTEFIELD` TEXTTABLE whose coded values are hex *strings*
        // (`bytes_hex` output — no `0x` prefix).  Both options must be
        // offered, and "FFFFFF" must round-trip — the old decimal-only
        // string parse silently dropped it, leaving an OFF-only dropdown.
        let json = serde_json::json!({
            "long_name": "ctrl",
            "byte_size": 3,
            "parameters": [{
                "long_name": "VW Common Control State",
                "byte_position": 0,
                "bit_position": 0,
                "parameter_type": "PHYS-CONST",
                "dop": {
                    "type": "DOP",
                    "coded_base_data_type": "A_BYTEFIELD",
                    "diag_coded_type": "STANDARD-LENGTH-TYPE",
                    "bit_length": 24,
                    "endianness": "big",
                    "physical_base_data_type": "A-UNICODE2STRING",
                    "compu_category": "TEXTTABLE",
                    "compu_scales": [
                        { "lower_limit": "000000", "upper_limit": "000000", "long_name": "OFF" },
                        { "lower_limit": "FFFFFF", "upper_limit": "FFFFFF", "long_name": "ON" }
                    ]
                }
            }]
        });
        let s: Structure = serde_json::from_value(json).unwrap();
        match value_input_for(&s.parameters[0]) {
            Some(ValueInput::Choice(opts)) => assert_eq!(opts, vec!["OFF", "ON"]),
            other => panic!("expected a two-option Choice, got {other:?}"),
        }
        let on = BTreeMap::from([(0usize, "ON".to_string())]);
        assert_eq!(
            encode_option_record(&s, &on).unwrap().unwrap(),
            vec![0xFF, 0xFF, 0xFF],
        );
        let off = BTreeMap::from([(0usize, "OFF".to_string())]);
        assert_eq!(
            encode_option_record(&s, &off).unwrap().unwrap(),
            vec![0x00, 0x00, 0x00],
        );
    }

    #[test]
    fn encode_variable_length_hex_value() {
        // A MIN-MAX-LENGTH byte field (no bit_length) → hex entry.
        let json = serde_json::json!({
            "long_name": "blob",
            "byte_size": 0,
            "parameters": [{
                "long_name": "payload",
                "byte_position": 0,
                "bit_position": 0,
                "parameter_type": "VALUE",
                "dop": {
                    "type": "DOP",
                    "coded_base_data_type": "A-BYTEFIELD",
                    "diag_coded_type": "MIN-MAX-LENGTH-TYPE",
                    "endianness": "big",
                    "physical_base_data_type": "A-BYTEFIELD",
                    "compu_category": "IDENTICAL"
                }
            }]
        });
        let s: Structure = serde_json::from_value(json).unwrap();
        let inputs = BTreeMap::from([(0usize, "DE AD BE EF".to_string())]);
        let encoded = encode_option_record(&s, &inputs).unwrap().unwrap();
        assert_eq!(encoded, vec![0xDE, 0xAD, 0xBE, 0xEF]);
    }

    #[test]
    fn read_param_extracts_subbyte() {
        // A 4-bit field at bit_position 4 of a 1-byte structure.
        let json = serde_json::json!({
            "long_name": "s",
            "byte_size": 1,
            "parameters": [{
                "long_name": "hi",
                "byte_position": 0,
                "bit_position": 4,
                "parameter_type": "VALUE",
                "dop": {
                    "type": "DOP",
                    "coded_base_data_type": "A-UINT32",
                    "diag_coded_type": "STANDARD-LENGTH-TYPE",
                    "bit_length": 4,
                    "endianness": "big",
                    "physical_base_data_type": "A-UINT32",
                    "compu_category": "IDENTICAL"
                }
            }]
        });
        let s: Structure = serde_json::from_value(json).unwrap();
        // byte 0xA5 = 1010_0101; bits [4..8) = 1010 = 0xA.
        assert_eq!(read_param(&[0xA5], &s.parameters[0]), Some(0xA));
    }

    #[test]
    fn encode_tolerates_underscore_phys_const() {
        // A `PHYS_CONST` spelled with an underscore must be treated exactly
        // like the hyphenated `PHYS-CONST` — editable, seeded from its
        // `constant` value.
        let json = serde_json::json!({
            "long_name": "pc",
            "byte_size": 1,
            "parameters": [{
                "long_name": "x",
                "byte_position": 0,
                "bit_position": 0,
                "parameter_type": "PHYS_CONST",
                "constant": { "data_type": "A_UINT32", "value": "7" },
                "dop": {
                    "type": "DOP",
                    "coded_base_data_type": "A-UINT32",
                    "diag_coded_type": "STANDARD-LENGTH-TYPE",
                    "bit_length": 8,
                    "endianness": "big",
                    "physical_base_data_type": "A-UINT32",
                    "compu_category": "IDENTICAL"
                }
            }]
        });
        let s: Structure = serde_json::from_value(json).unwrap();
        let inputs = prefill_defaults(&s);
        assert_eq!(inputs.get(&0).map(String::as_str), Some("7"));
        let encoded = encode_option_record(&s, &inputs).unwrap().unwrap();
        assert_eq!(encoded, vec![7]);
    }

    #[test]
    fn prefill_defaults_seeds_single_option_texttable() {
        // A TEXTTABLE VALUE parameter with exactly one option and no
        // database default — the DQ250 `Basic_Adjustment_Transmission`
        // shape.  `prefill_defaults` must pre-select the lone option so the
        // routine isn't blocked on "needs a value".
        let json = serde_json::json!({
            "long_name": "reset",
            "byte_size": 2,
            "parameters": [{
                "long_name": "Reset of Adaption Values",
                "byte_position": 0,
                "bit_position": 0,
                "parameter_type": "VALUE",
                "dop": {
                    "type": "DOP",
                    "coded_base_data_type": "A-BYTEFIELD",
                    "diag_coded_type": "STANDARD-LENGTH-TYPE",
                    "bit_length": 16,
                    "endianness": "big",
                    "physical_base_data_type": "A-UNICODE2STRING",
                    "compu_category": "TEXTTABLE",
                    "compu_scales": [
                        { "lower_limit": 0, "upper_limit": 0, "long_name": "not available" }
                    ]
                }
            }]
        });
        let s: Structure = serde_json::from_value(json).unwrap();
        let inputs = prefill_defaults(&s);
        assert_eq!(inputs.get(&0).map(String::as_str), Some("not available"));
        let encoded = encode_option_record(&s, &inputs).unwrap().unwrap();
        assert_eq!(encoded, vec![0x00, 0x00]);
    }

    #[test]
    fn prefill_defaults_skips_multi_option_texttable() {
        // A TEXTTABLE with two options is ambiguous — leave it for the user.
        let json = serde_json::json!({
            "long_name": "pick",
            "byte_size": 1,
            "parameters": [{
                "long_name": "mode",
                "byte_position": 0,
                "bit_position": 0,
                "parameter_type": "VALUE",
                "dop": {
                    "type": "DOP",
                    "coded_base_data_type": "A-UINT32",
                    "diag_coded_type": "STANDARD-LENGTH-TYPE",
                    "bit_length": 8,
                    "endianness": "big",
                    "physical_base_data_type": "A-UNICODE2STRING",
                    "compu_category": "TEXTTABLE",
                    "compu_scales": [
                        { "lower_limit": 0, "upper_limit": 0, "long_name": "OFF" },
                        { "lower_limit": 1, "upper_limit": 1, "long_name": "ON" }
                    ]
                }
            }]
        });
        let s: Structure = serde_json::from_value(json).unwrap();
        assert!(prefill_defaults(&s).is_empty());
    }

    /// The empty `Routine Control Type` option record: one `VALUE` parameter
    /// whose DOP is a MIN-MAX-LENGTH bytefield with `min_length`/`max_length`
    /// both 0 (MCD's `DOP_BYTEFIELDEmpty`).  The database itself says the
    /// field carries no bytes, so it must encode with no user input — and
    /// `value_input_for` must offer no widget for it.
    fn empty_routine_control_type() -> Structure {
        let json = serde_json::json!({
            "long_name": "Struktur Routine Control Type",
            "byte_size": null,
            "parameters": [{
                "long_name": "Routine Control Type",
                "byte_position": 0,
                "bit_position": 0,
                "parameter_type": "VALUE",
                "dop": {
                    "type": "DOP",
                    "coded_base_data_type": "A_BYTEFIELD",
                    "diag_coded_type": "MIN-MAX-LENGTH-TYPE",
                    "min_length": 0,
                    "max_length": 0,
                    "termination": "END-OF-PDU",
                    "endianness": "big",
                    "physical_base_data_type": "A_BYTEFIELD",
                    "compu_category": "IDENTICAL"
                }
            }]
        });
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn empty_option_record_offers_no_widget() {
        // `max_length` 0 → no editable field at all.
        let s = empty_routine_control_type();
        assert!(value_input_for(&s.parameters[0]).is_none());
    }

    #[test]
    fn empty_option_record_encodes_without_input() {
        // A routine whose only request parameter is the empty option record
        // must Start with no user input — the encoder packs zero bytes.
        let s = empty_routine_control_type();
        assert_eq!(
            encode_option_record(&s, &BTreeMap::new()).unwrap(),
            Some(Vec::new()),
        );
        // …and `prefill_defaults` finds nothing to seed.
        assert!(prefill_defaults(&s).is_empty());
    }

    #[test]
    fn optional_var_length_blank_input_is_ok() {
        // A genuinely variable-length field (`min_length` 0, `max_length`
        // large) is optional: a blank input encodes nothing rather than
        // erroring, but a supplied hex string still packs through.
        let json = serde_json::json!({
            "long_name": "opt",
            "byte_size": null,
            "parameters": [{
                "long_name": "payload",
                "byte_position": 0,
                "bit_position": 0,
                "parameter_type": "VALUE",
                "dop": {
                    "type": "DOP",
                    "coded_base_data_type": "A_BYTEFIELD",
                    "diag_coded_type": "MIN-MAX-LENGTH-TYPE",
                    "min_length": 0,
                    "max_length": 65535,
                    "termination": "END-OF-PDU",
                    "endianness": "big",
                    "physical_base_data_type": "A_BYTEFIELD",
                    "compu_category": "IDENTICAL"
                }
            }]
        });
        let s: Structure = serde_json::from_value(json).unwrap();
        assert_eq!(
            encode_option_record(&s, &BTreeMap::new()).unwrap(),
            Some(Vec::new())
        );
        let inputs = BTreeMap::from([(0usize, "DE AD".to_string())]);
        assert_eq!(
            encode_option_record(&s, &inputs).unwrap(),
            Some(vec![0xDE, 0xAD]),
        );
    }

    #[test]
    fn prefill_then_encode_round_trips() {
        // Reading a record, pre-filling the edit fields, then re-encoding
        // with no edits must reproduce the original bytes exactly.
        let s = value_param_structure();
        let inputs = prefill_inputs(&s, &[0x5A]);
        assert_eq!(inputs.get(&0).map(String::as_str), Some("90"));
        let encoded = encode_option_record(&s, &inputs).unwrap().unwrap();
        assert_eq!(encoded, vec![0x5A]);
    }

    /// Mirror of AUE41's `Verify_partial_software_checksum` (RID 0x544) option
    /// record: two LENGTH-KEY parameters packed into byte 0 (12 + 4 bits)
    /// followed by two `PARAM-LENGTH-INFO-TYPE` VALUE byte-fields. The
    /// encoder must:
    ///   1. lay out the two variable-length VALUEs sequentially starting at
    ///      the static prefix's end (byte 2),
    ///   2. write each VALUE's byte length into its paired LENGTH-KEY
    ///      (matched by `length_key_short_name` → `short_name`),
    ///   3. NOT prompt the user for the LENGTH-KEY fields.
    fn verify_partial_software_checksum_structure() -> Structure {
        let json = serde_json::json!({
            "long_name": "Verify_partial_software_checksum",
            "byte_size": null,
            "parameters": [
                {
                    "long_name": "Length Identifier - Checksum/Signature",
                    "short_name": "Param_LengtIdentCheckSigna",
                    "byte_position": 0,
                    "bit_position": 0,
                    "parameter_type": "LENGTH-KEY",
                    "dop": {
                        "type": "DOP",
                        "coded_base_data_type": "A_UINT32",
                        "diag_coded_type": "STANDARD-LENGTH-TYPE",
                        "bit_length": 12,
                        "bit_mask": "0FFF",
                        "endianness": "big",
                        "physical_base_data_type": "A_UINT32",
                        "compu_category": "LINEAR",
                        "compu_scale": {
                            "coded_lower_limit": { "type": "INFINITE", "value": null },
                            "coded_upper_limit": { "type": "INFINITE", "value": null },
                            "physical_lower_limit": { "type": "INFINITE", "value": null },
                            "physical_upper_limit": { "type": "INFINITE", "value": null },
                            "formula": "(0.0 + (x * 8.0)) / 1.0"
                        }
                    }
                },
                {
                    "long_name": "Length Identifier - Memory Address",
                    "short_name": "Param_LengtIdentMemorAddre",
                    "byte_position": 0,
                    "bit_position": 4,
                    "parameter_type": "LENGTH-KEY",
                    "dop": {
                        "type": "DOP",
                        "coded_base_data_type": "A_UINT32",
                        "diag_coded_type": "STANDARD-LENGTH-TYPE",
                        "bit_length": 4,
                        "bit_mask": "0F",
                        "endianness": "big",
                        "physical_base_data_type": "A_UINT32",
                        "compu_category": "LINEAR",
                        "compu_scale": {
                            "coded_lower_limit": { "type": "INFINITE", "value": null },
                            "coded_upper_limit": { "type": "INFINITE", "value": null },
                            "physical_lower_limit": { "type": "INFINITE", "value": null },
                            "physical_upper_limit": { "type": "INFINITE", "value": null },
                            "formula": "(0.0 + (x * 8.0)) / 1.0"
                        }
                    }
                },
                {
                    "long_name": "Memory Address",
                    "short_name": "Param_MemorAddre",
                    "byte_position": 2,
                    "bit_position": 0,
                    "parameter_type": "VALUE",
                    "dop": {
                        "type": "DOP",
                        "coded_base_data_type": "A_BYTEFIELD",
                        "diag_coded_type": "PARAM-LENGTH-INFO-TYPE",
                        "bit_length": null,
                        "length_key_short_name": "Param_LengtIdentMemorAddre",
                        "endianness": "big",
                        "physical_base_data_type": "A_BYTEFIELD",
                        "compu_category": "IDENTICAL"
                    }
                },
                {
                    "long_name": "Checksum/Signature",
                    "short_name": "Param_CheckSigna",
                    "byte_position": 2,
                    "bit_position": 0,
                    "parameter_type": "VALUE",
                    "dop": {
                        "type": "DOP",
                        "coded_base_data_type": "A_BYTEFIELD",
                        "diag_coded_type": "PARAM-LENGTH-INFO-TYPE",
                        "bit_length": null,
                        "length_key_short_name": "Param_LengtIdentCheckSigna",
                        "endianness": "big",
                        "physical_base_data_type": "A_BYTEFIELD",
                        "compu_category": "IDENTICAL"
                    }
                }
            ]
        });
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn length_key_paired_value_encodes() {
        // User supplies a 4-byte memory address and a 4-byte checksum.
        // Expected layout:
        //   byte 0 — high nibble = mem-addr length (4), low nibble = high
        //            nibble of checksum length (0)
        //   byte 1 — low byte of checksum length (4) → 0x04
        //   bytes 2..6 — memory address
        //   bytes 6..10 — checksum
        let s = verify_partial_software_checksum_structure();
        let inputs = BTreeMap::from([
            (2usize, "12 34 56 78".to_string()), // Memory Address
            (3usize, "DE AD BE EF".to_string()), // Checksum/Signature
        ]);
        let encoded = encode_option_record(&s, &inputs).unwrap().unwrap();
        assert_eq!(
            encoded,
            vec![0x40, 0x04, 0x12, 0x34, 0x56, 0x78, 0xDE, 0xAD, 0xBE, 0xEF],
        );
    }

    #[test]
    fn length_key_parameters_have_no_input_widget() {
        // The two LENGTH-KEY parameters must NOT prompt the user; only the
        // two VALUE parameters do.
        let s = verify_partial_software_checksum_structure();
        assert!(
            value_input_for(&s.parameters[0]).is_none(),
            "LENGTH-KEY 1 should not be editable"
        );
        assert!(
            value_input_for(&s.parameters[1]).is_none(),
            "LENGTH-KEY 2 should not be editable"
        );
        assert!(matches!(
            value_input_for(&s.parameters[2]),
            Some(ValueInput::Hex),
        ));
        assert!(matches!(
            value_input_for(&s.parameters[3]),
            Some(ValueInput::Hex),
        ));
    }

    #[test]
    fn length_key_with_empty_payload_encodes_zero_lengths() {
        // Both VALUE inputs blank → the structure encodes as only the 2-byte
        // LENGTH-KEY prefix, both fields zero.
        let s = verify_partial_software_checksum_structure();
        let inputs = BTreeMap::from([(2usize, "".to_string()), (3usize, "".to_string())]);
        let encoded = encode_option_record(&s, &inputs).unwrap().unwrap();
        assert_eq!(encoded, vec![0x00, 0x00]);
    }
}
