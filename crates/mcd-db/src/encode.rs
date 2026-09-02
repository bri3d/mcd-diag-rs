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

use crate::model::{Dop, LeafDop, ParamKind, Parameter, Structure};
use crate::scalar;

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
        if p.kind() == ParamKind::Other {
            return Err(format!(
                "parameter '{}' has unsupported type {}",
                p.display_name().unwrap_or("?"),
                p.parameter_type.as_deref().unwrap_or("<none>")
            ));
        }
    }
    // Compute required buffer size — explicit byte_size if available, else
    // derived from the highest fixed-width parameter end-byte.  A
    // variable-length VALUE parameter grows the buffer as it is encoded.
    let mut size = structure.byte_size.unwrap_or(0) as usize;
    for p in &structure.parameters {
        size = size.max(scalar::leaf_end(p).unwrap_or(0));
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
        .any(|p| p.kind() == ParamKind::LengthKey);

    for (idx, p) in structure.parameters.iter().enumerate() {
        match p.kind() {
            ParamKind::Reserved => {} // already zero-padded
            // Deferred — written in the second pass once dynamic VALUE
            // lengths are known.
            ParamKind::LengthKey => {}
            ParamKind::CodedConst => {
                let value = p.const_scalar().ok_or_else(|| {
                    format!(
                        "CODED-CONST '{}' has no constant value",
                        p.display_name().unwrap_or("?")
                    )
                })?;
                let raw = coded_from_scalar(leaf_of(p)?, value).ok_or_else(|| {
                    format!(
                        "CODED-CONST '{}' constant is neither a number nor a known option",
                        p.display_name().unwrap_or("?")
                    )
                })?;
                scalar::write_param(&mut buf, p, raw)?;
            }
            // `PHYS-CONST` carries a fixed default but is user-editable in
            // Output Tests — encode identically to `VALUE`.
            ParamKind::Value | ParamKind::PhysConst => {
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
            ParamKind::MatchingRequestParam | ParamKind::Other => {
                unreachable!("eligibility loop above rejects every other type")
            }
        }
    }

    // Second pass: fill each LENGTH-KEY with the encoded byte length of the
    // sibling parameter it identifies. An orphan LENGTH-KEY (no paired
    // PARAM-LENGTH-INFO-TYPE VALUE) gets 0, which is what an empty payload
    // would say.
    if has_length_key {
        for p in &structure.parameters {
            if p.kind() != ParamKind::LengthKey {
                continue;
            }
            let short = p.short_name.as_deref().ok_or_else(|| {
                format!(
                    "LENGTH-KEY '{}' has no short_name",
                    p.display_name().unwrap_or("?")
                )
            })?;
            let length = dynamic_lengths.get(short).copied().unwrap_or(0);
            scalar::write_param(&mut buf, p, length)?;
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
    if !p.kind().is_editable() {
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
            scalar::write_param(buf, p, coded)
        }
        ValueInput::Number { .. } => {
            let leaf = leaf_of(p)?;
            let coded = encode_number(leaf, input).map_err(|e| format!("'{name}': {e}"))?;
            scalar::write_param(buf, p, coded)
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

/// The coded value a database constant names.
///
/// A string is a TEXTTABLE *label*, not a number: `A_UNICODE2STRING`
/// defaults read `"On"`, `"1 second"`, `"100"` — that last one names an
/// option, it is not decimal 100. Resolve it through the table first, and
/// only then fall back to [`scalar::json_u64`] for a genuine numeric or
/// `bytes_hex` constant.
pub(crate) fn coded_from_scalar(leaf: &LeafDop, value: &serde_json::Value) -> Option<u64> {
    if let Some(label) = value.as_str() {
        if let Some((_, coded)) = texttable_options(leaf)
            .into_iter()
            .find(|(option, _)| option == label)
        {
            return Some(coded);
        }
    }
    scalar::json_u64(value)
}

fn leaf_of(p: &Parameter) -> Result<&LeafDop, String> {
    scalar::leaf_of(p).ok_or_else(|| "parameter has no leaf DOP".into())
}

/// `(label, coded value)` pairs for a `TEXTTABLE` leaf, in dump order.
/// Scales whose coded value isn't a plain integer are skipped.
pub(crate) fn texttable_options(leaf: &LeafDop) -> Vec<(String, u64)> {
    leaf.compu_scales
        .iter()
        .filter_map(|s| {
            let coded = scalar::json_u64(&s.lower_limit)?;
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
            let coded = scalar::read_param(raw, p)?;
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
            let coded = scalar::read_param(raw, p)?;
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
            Some(hex_bytes(&raw[start..]))
        }
    }
}

/// Space-separated uppercase hex (`[0xDE, 0xAD] → "DE AD"`); [`parse_hex`]
/// accepts this shape back.
pub fn hex_bytes(bytes: &[u8]) -> String {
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
    use serde_json::{json, Value};

    // ─── Fixture builders ───────────────────────────────────────────────────
    //
    // The tests differ in a handful of DOP fields; spelling out the whole tree
    // each time buried what each one was actually about.

    /// A fixed-width `STANDARD-LENGTH-TYPE` IDENTICAL leaf.
    fn int(bits: u32) -> Value {
        json!({
            "type": "DOP",
            "coded_base_data_type": "A-UINT32",
            "diag_coded_type": "STANDARD-LENGTH-TYPE",
            "bit_length": bits,
            "encoding": "NONE",
            "endianness": "big",
            "physical_base_data_type": "A-UINT32",
            "compu_category": "IDENTICAL"
        })
    }

    /// A fixed-width TEXTTABLE leaf over `(coded value, label)` options. The
    /// coded values are `Value`s because the database spells a byte-field's
    /// as a separator-free hex string.
    fn texttable(bits: u32, coded_type: &str, options: &[(Value, &str)]) -> Value {
        let scales: Vec<Value> = options
            .iter()
            .map(|(coded, label)| {
                json!({ "lower_limit": coded, "upper_limit": coded, "long_name": label })
            })
            .collect();
        json!({
            "type": "DOP",
            "coded_base_data_type": coded_type,
            "diag_coded_type": "STANDARD-LENGTH-TYPE",
            "bit_length": bits,
            "endianness": "big",
            "physical_base_data_type": "A-UNICODE2STRING",
            "compu_category": "TEXTTABLE",
            "compu_scales": scales
        })
    }

    /// A `MIN-MAX-LENGTH-TYPE` byte field. `max_length` 0 is MCD's
    /// `DOP_BYTEFIELDEmpty` placeholder — a field that carries no bytes.
    fn bytefield(min_length: u32, max_length: u32) -> Value {
        json!({
            "type": "DOP",
            "coded_base_data_type": "A_BYTEFIELD",
            "diag_coded_type": "MIN-MAX-LENGTH-TYPE",
            "min_length": min_length,
            "max_length": max_length,
            "termination": "END-OF-PDU",
            "endianness": "big",
            "physical_base_data_type": "A_BYTEFIELD",
            "compu_category": "IDENTICAL"
        })
    }

    /// A `PARAM-LENGTH-INFO-TYPE` byte field whose length is carried by the
    /// LENGTH-KEY parameter named `length_key`.
    fn sized_bytefield(length_key: &str) -> Value {
        json!({
            "type": "DOP",
            "coded_base_data_type": "A_BYTEFIELD",
            "diag_coded_type": "PARAM-LENGTH-INFO-TYPE",
            "bit_length": null,
            "length_key_short_name": length_key,
            "endianness": "big",
            "physical_base_data_type": "A_BYTEFIELD",
            "compu_category": "IDENTICAL"
        })
    }

    /// A LINEAR leaf — the shape a LENGTH-KEY carries in the real database.
    fn linear(bits: u32, bit_mask: &str, formula: &str) -> Value {
        let infinite = json!({ "type": "INFINITE", "value": null });
        json!({
            "type": "DOP",
            "coded_base_data_type": "A_UINT32",
            "diag_coded_type": "STANDARD-LENGTH-TYPE",
            "bit_length": bits,
            "bit_mask": bit_mask,
            "endianness": "big",
            "physical_base_data_type": "A_UINT32",
            "compu_category": "LINEAR",
            "compu_scale": {
                "coded_lower_limit": infinite,
                "coded_upper_limit": infinite,
                "physical_lower_limit": infinite,
                "physical_upper_limit": infinite,
                "formula": formula
            }
        })
    }

    /// One parameter at `byte`/`bit`. Chain [`with`] for the odds and ends
    /// (`constant`, `default_value`, `short_name`).
    fn param(name: &str, kind: &str, byte: u32, bit: u32, dop: Value) -> Value {
        json!({
            "long_name": name,
            "byte_position": byte,
            "bit_position": bit,
            "parameter_type": kind,
            "dop": dop
        })
    }

    fn with(mut p: Value, key: &str, value: Value) -> Value {
        p[key] = value;
        p
    }

    /// The `{ data_type, value }` wrapper `constant` / `default_value` use.
    fn scalar_value(data_type: &str, value: Value) -> Value {
        json!({ "data_type": data_type, "value": value })
    }

    fn structure(byte_size: Option<u32>, parameters: Vec<Value>) -> Structure {
        serde_json::from_value(json!({
            "long_name": "s",
            "byte_size": byte_size,
            "parameters": parameters
        }))
        .unwrap()
    }

    fn inputs(pairs: &[(usize, &str)]) -> BTreeMap<usize, String> {
        pairs.iter().map(|(i, v)| (*i, (*v).to_string())).collect()
    }

    // ─── Encoding ───────────────────────────────────────────────────────────

    #[test]
    fn encode_coded_const_24bit_be() {
        let s = structure(
            Some(3),
            vec![with(
                param("opt", "CODED-CONST", 0, 0, int(24)),
                "constant",
                scalar_value("A_UINT32", json!(0x400000u32)),
            )],
        );
        let encoded = encode_option_record(&s, &BTreeMap::new()).unwrap().unwrap();
        assert_eq!(encoded, vec![0x40, 0x00, 0x00]);
    }

    #[test]
    fn encode_no_request_means_no_option() {
        let s = structure(Some(0), vec![]);
        assert_eq!(encode_option_record(&s, &BTreeMap::new()).unwrap(), None);
    }

    /// A single 8-bit IDENTICAL `VALUE` parameter — needs a user input.
    fn value_param_structure() -> Structure {
        structure(Some(1), vec![param("x", "VALUE", 0, 0, int(8))])
    }

    #[test]
    fn encode_value_param_needs_input() {
        // No input supplied → the encoder reports the missing value
        // instead of producing bytes.
        assert!(encode_option_record(&value_param_structure(), &BTreeMap::new()).is_err());
    }

    #[test]
    fn encode_value_param_with_input() {
        let s = value_param_structure();
        let encoded = encode_option_record(&s, &inputs(&[(0, "42")]))
            .unwrap()
            .unwrap();
        assert_eq!(encoded, vec![42]);
    }

    #[test]
    fn encode_texttable_value_picks_coded() {
        // The user picks a label; the encoder packs the matching coded value.
        let s = structure(
            Some(1),
            vec![param(
                "mode",
                "VALUE",
                0,
                0,
                texttable(
                    8,
                    "A-UINT32",
                    &[(json!(161), "Entry 1"), (json!(162), "Entry 2")],
                ),
            )],
        );
        let encoded = encode_option_record(&s, &inputs(&[(0, "Entry 2")]))
            .unwrap()
            .unwrap();
        assert_eq!(encoded, vec![162]);
        // An input that isn't one of the offered options is rejected.
        assert!(encode_option_record(&s, &inputs(&[(0, "Entry 9")])).is_err());
    }

    #[test]
    fn encode_bytefield_texttable_offers_every_option() {
        // The 24-bit "VW Common Control State" Output-Test shape: an
        // `A_BYTEFIELD` TEXTTABLE whose coded values are hex *strings*
        // (`bytes_hex` output — no `0x` prefix).  Both options must be
        // offered, and "FFFFFF" must round-trip — a decimal-only string parse
        // silently drops it, leaving an OFF-only dropdown.
        let s = structure(
            Some(3),
            vec![param(
                "VW Common Control State",
                "PHYS-CONST",
                0,
                0,
                texttable(
                    24,
                    "A_BYTEFIELD",
                    &[(json!("000000"), "OFF"), (json!("FFFFFF"), "ON")],
                ),
            )],
        );
        match value_input_for(&s.parameters[0]) {
            Some(ValueInput::Choice(opts)) => assert_eq!(opts, vec!["OFF", "ON"]),
            other => panic!("expected a two-option Choice, got {other:?}"),
        }
        assert_eq!(
            encode_option_record(&s, &inputs(&[(0, "ON")]))
                .unwrap()
                .unwrap(),
            vec![0xFF, 0xFF, 0xFF],
        );
        assert_eq!(
            encode_option_record(&s, &inputs(&[(0, "OFF")]))
                .unwrap()
                .unwrap(),
            vec![0x00, 0x00, 0x00],
        );
    }

    #[test]
    fn encode_variable_length_hex_value() {
        // A MIN-MAX-LENGTH byte field (no bit_length) → hex entry.
        let s = structure(
            Some(0),
            vec![param("payload", "VALUE", 0, 0, bytefield(0, 65535))],
        );
        let encoded = encode_option_record(&s, &inputs(&[(0, "DE AD BE EF")]))
            .unwrap()
            .unwrap();
        assert_eq!(encoded, vec![0xDE, 0xAD, 0xBE, 0xEF]);
    }

    #[test]
    fn read_param_extracts_subbyte() {
        // A 4-bit field at bit_position 4 of a 1-byte structure.
        let s = structure(Some(1), vec![param("hi", "VALUE", 0, 4, int(4))]);
        // byte 0xA5 = 1010_0101; bits [4..8) = 1010 = 0xA.
        assert_eq!(scalar::read_param(&[0xA5], &s.parameters[0]), Some(0xA));
    }

    #[test]
    fn encode_tolerates_underscore_phys_const() {
        // A `PHYS_CONST` spelled with an underscore must be treated exactly
        // like the hyphenated `PHYS-CONST` — editable, seeded from its
        // `constant` value.
        let s = structure(
            Some(1),
            vec![with(
                param("x", "PHYS_CONST", 0, 0, int(8)),
                "constant",
                scalar_value("A_UINT32", json!("7")),
            )],
        );
        let seeded = prefill_defaults(&s);
        assert_eq!(seeded.get(&0).map(String::as_str), Some("7"));
        let encoded = encode_option_record(&s, &seeded).unwrap().unwrap();
        assert_eq!(encoded, vec![7]);
    }

    // ─── Pre-fill ───────────────────────────────────────────────────────────

    #[test]
    fn prefill_defaults_seeds_single_option_texttable() {
        // One option and no database default — the DQ250
        // `Basic_Adjustment_Transmission` shape. The lone option must be
        // pre-selected so the routine isn't blocked on "needs a value".
        let s = structure(
            Some(2),
            vec![param(
                "Reset of Adaption Values",
                "VALUE",
                0,
                0,
                texttable(16, "A-BYTEFIELD", &[(json!(0), "not available")]),
            )],
        );
        let seeded = prefill_defaults(&s);
        assert_eq!(seeded.get(&0).map(String::as_str), Some("not available"));
        let encoded = encode_option_record(&s, &seeded).unwrap().unwrap();
        assert_eq!(encoded, vec![0x00, 0x00]);
    }

    #[test]
    fn prefill_defaults_skips_multi_option_texttable() {
        // Two options are ambiguous — leave the choice to the user.
        let s = structure(
            Some(1),
            vec![param(
                "mode",
                "VALUE",
                0,
                0,
                texttable(8, "A-UINT32", &[(json!(0), "OFF"), (json!(1), "ON")]),
            )],
        );
        assert!(prefill_defaults(&s).is_empty());
    }

    #[test]
    fn prefill_then_encode_round_trips() {
        // Reading a record, pre-filling the edit fields, then re-encoding
        // with no edits must reproduce the original bytes exactly.
        let s = value_param_structure();
        let seeded = prefill_inputs(&s, &[0x5A]);
        assert_eq!(seeded.get(&0).map(String::as_str), Some("90"));
        let encoded = encode_option_record(&s, &seeded).unwrap().unwrap();
        assert_eq!(encoded, vec![0x5A]);
    }

    // ─── Empty and optional variable-length fields ──────────────────────────

    /// The empty `Routine Control Type` option record: one `VALUE` parameter
    /// whose DOP is a MIN-MAX-LENGTH bytefield with `min_length`/`max_length`
    /// both 0 (MCD's `DOP_BYTEFIELDEmpty`). The database itself says the field
    /// carries no bytes, so it must encode with no user input.
    fn empty_routine_control_type() -> Structure {
        structure(
            None,
            vec![param(
                "Routine Control Type",
                "VALUE",
                0,
                0,
                bytefield(0, 0),
            )],
        )
    }

    #[test]
    fn empty_option_record_offers_no_widget() {
        // `max_length` 0 → no editable field at all.
        let s = empty_routine_control_type();
        assert!(value_input_for(&s.parameters[0]).is_none());
    }

    #[test]
    fn empty_option_record_encodes_without_input() {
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
        let s = structure(
            None,
            vec![param("payload", "VALUE", 0, 0, bytefield(0, 65535))],
        );
        assert_eq!(
            encode_option_record(&s, &BTreeMap::new()).unwrap(),
            Some(Vec::new())
        );
        assert_eq!(
            encode_option_record(&s, &inputs(&[(0, "DE AD")])).unwrap(),
            Some(vec![0xDE, 0xAD]),
        );
    }

    // ─── LENGTH-KEY pairing ─────────────────────────────────────────────────

    /// Mirror of AUE41's `Verify_partial_software_checksum` (RID 0x544) option
    /// record: two LENGTH-KEY parameters packed into byte 0 (12 + 4 bits)
    /// followed by two `PARAM-LENGTH-INFO-TYPE` VALUE byte-fields. The
    /// encoder must lay the two variable-length VALUEs out sequentially from
    /// the static prefix's end, write each one's byte length into its paired
    /// LENGTH-KEY, and never prompt the user for a LENGTH-KEY.
    fn verify_partial_software_checksum_structure() -> Structure {
        const SCALE: &str = "(0.0 + (x * 8.0)) / 1.0";
        let key = |name: &str, bits: u32, bit: u32, mask: &str| {
            with(
                param(name, "LENGTH-KEY", 0, bit, linear(bits, mask, SCALE)),
                "short_name",
                json!(name),
            )
        };
        let field = |name: &str, length_key: &str| {
            with(
                param(name, "VALUE", 2, 0, sized_bytefield(length_key)),
                "short_name",
                json!(name),
            )
        };
        structure(
            None,
            vec![
                key("Param_LengtIdentCheckSigna", 12, 0, "0FFF"),
                key("Param_LengtIdentMemorAddre", 4, 4, "0F"),
                field("Param_MemorAddre", "Param_LengtIdentMemorAddre"),
                field("Param_CheckSigna", "Param_LengtIdentCheckSigna"),
            ],
        )
    }

    #[test]
    fn length_key_paired_value_encodes() {
        // A 4-byte memory address and a 4-byte checksum. Expected layout:
        //   byte 0 — high nibble = mem-addr length (4), low nibble = high
        //            nibble of checksum length (0)
        //   byte 1 — low byte of checksum length (4) → 0x04
        //   bytes 2..6 — memory address, 6..10 — checksum
        let s = verify_partial_software_checksum_structure();
        let encoded = encode_option_record(&s, &inputs(&[(2, "12 34 56 78"), (3, "DE AD BE EF")]))
            .unwrap()
            .unwrap();
        assert_eq!(
            encoded,
            vec![0x40, 0x04, 0x12, 0x34, 0x56, 0x78, 0xDE, 0xAD, 0xBE, 0xEF],
        );
    }

    #[test]
    fn length_key_parameters_have_no_input_widget() {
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
        // Both VALUE inputs blank → only the 2-byte LENGTH-KEY prefix.
        let s = verify_partial_software_checksum_structure();
        let encoded = encode_option_record(&s, &inputs(&[(2, ""), (3, "")]))
            .unwrap()
            .unwrap();
        assert_eq!(encoded, vec![0x00, 0x00]);
    }
}
