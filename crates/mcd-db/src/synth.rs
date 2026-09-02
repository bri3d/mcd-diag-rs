//! Synthesize a representative raw byte buffer for a DOP [`Structure`].
//!
//! This is the rough inverse of [`crate::codec`]: instead of decoding bytes
//! the ECU sent, it *fabricates* a plausible response payload for a DID /
//! routine-result / freeze-frame structure so an offline fixture can stand
//! in for a real control module.
//!
//! It is deliberately a low-fidelity MVP — the goal is a buffer of the
//! **correct length** that the decoder accepts without `Error` rows, not
//! realistic physical values:
//!
//! * the buffer is zero-filled, then every leaf parameter carrying a
//!   `default_value` in the database (notably `CODED-CONST`) is packed in;
//! * `VALUE` parameters with no default stay zero — they decode to `0` /
//!   the first TEXTTABLE option, which is fine for clicking through a UI;
//! * nested structures, end-of-PDU / static / dynamic fields and MUX
//!   selectors are all sized so the decoder has enough bytes to walk.
//!
//! The length is intentionally biased *long*: the codec ignores trailing
//! bytes but emits `Error` rows when a field runs past the payload.

use crate::model::{Dop, LeafDop, Parameter, Structure};
use crate::scalar;

/// Byte length assumed for a variable-length leaf (string / byte-field
/// with no fixed `bit_length`).
const SAMPLE_VAR_LEN: usize = 8;

/// Upper bound on synthesized repeating-field elements, so a `STATIC-FIELD`
/// declaring a huge `fixed_number_of_items` can't blow the buffer up.
const MAX_ITEMS: usize = 64;

/// Build a representative raw payload for `structure`.
///
/// The returned buffer is the structure's natural byte length (see the
/// module docs); it may be empty for a zero-length structure.
pub fn synth_structure(structure: &Structure) -> Vec<u8> {
    let len = structure_len(structure);
    let mut buf = vec![0u8; len];
    fill_structure(structure, &mut buf, 0);
    buf
}

// ─── Length computation ─────────────────────────────────────────────────────

/// Natural byte length of a structure: the larger of its declared
/// `byte_size` and the highest end-byte of any parameter.
fn structure_len(s: &Structure) -> usize {
    let mut len = s.byte_size.unwrap_or(0) as usize;
    for p in &s.parameters {
        len = len.max(param_end(p));
    }
    len
}

/// Exclusive end byte a parameter occupies within its parent structure.
fn param_end(p: &Parameter) -> usize {
    let bp = p.byte_position.unwrap_or(0) as usize;
    match &p.dop {
        // A variable-length leaf has no declared extent; reserve a sample.
        Some(Dop::Leaf(_)) => scalar::leaf_end(p).unwrap_or(bp + SAMPLE_VAR_LEN),
        Some(Dop::Structure(inner)) => bp + structure_len(inner),
        Some(
            d @ (Dop::EndOfPdu { .. }
            | Dop::StaticField { .. }
            | Dop::DynamicLengthField { .. }
            | Dop::DynamicEndmarkerField { .. }),
        ) => {
            let elem = d.child_structure().map(structure_len).unwrap_or(0).max(1);
            bp + elem * repeat_count(d)
        }
        Some(Dop::Mux {
            switch_key,
            cases,
            default_case,
            byte_position,
        }) => {
            let region = byte_position.map(|v| v as usize).unwrap_or(bp);
            let key_bytes = switch_key
                .bit_length
                .map(|b| (b as usize).div_ceil(8))
                .unwrap_or(1);
            let case_len = default_case
                .as_deref()
                .or(cases.first())
                .and_then(|c| c.structure.as_ref())
                .map(structure_len)
                .unwrap_or(0);
            region + key_bytes.max(case_len).max(1)
        }
        None => bp + 1,
    }
}

/// How many elements to synthesize for a repeating field.
fn repeat_count(d: &Dop) -> usize {
    let declared = match d {
        Dop::EndOfPdu { min_repeats, .. } => min_repeats.unwrap_or(1),
        Dop::StaticField {
            fixed_number_of_items,
            ..
        } => fixed_number_of_items.unwrap_or(1),
        _ => 1,
    } as usize;
    declared.clamp(1, MAX_ITEMS)
}

// ─── Buffer fill ────────────────────────────────────────────────────────────

fn fill_structure(s: &Structure, buf: &mut [u8], base: usize) {
    for p in &s.parameters {
        fill_parameter(p, buf, base);
    }
}

fn fill_parameter(p: &Parameter, buf: &mut [u8], base: usize) {
    let bp = base + p.byte_position.unwrap_or(0) as usize;
    match &p.dop {
        Some(Dop::Leaf(leaf)) => {
            if let Some(default) = p.fixed_or_default() {
                write_leaf_default(leaf, p.bit_position, default, buf, bp);
            }
        }
        Some(Dop::Structure(inner)) => fill_structure(inner, buf, bp),
        Some(
            d @ (Dop::EndOfPdu { .. }
            | Dop::StaticField { .. }
            | Dop::DynamicLengthField { .. }
            | Dop::DynamicEndmarkerField { .. }),
        ) => {
            if let Some(inner) = d.child_structure() {
                let elem = structure_len(inner).max(1);
                for i in 0..repeat_count(d) {
                    fill_structure(inner, buf, bp + i * elem);
                }
            }
        }
        // MUX: leave the switch key and case region zero.  The decoder will
        // read key 0, pick the matching / default case, and decode its
        // parameters from the zeroed bytes — good enough for an MVP fixture.
        Some(Dop::Mux { .. }) | None => {}
    }
}

/// Pack a leaf parameter's database `default_value` into the buffer.
fn write_leaf_default(
    leaf: &LeafDop,
    bit_position: u32,
    value: &serde_json::Value,
    buf: &mut [u8],
    bp: usize,
) {
    if leaf.is_text() {
        if let Some(s) = value.as_str() {
            let cap = match leaf.bit_length {
                Some(bits) => (bits as usize / 8).min(buf.len().saturating_sub(bp)),
                None => buf.len().saturating_sub(bp),
            };
            for (i, &b) in s.as_bytes().iter().take(cap).enumerate() {
                buf[bp + i] = b;
            }
        }
        return;
    }

    // Best effort: a default that does not fit is simply left zero.
    let (Some(bits), Some(raw)) = (
        leaf.bit_length,
        crate::encode::coded_from_scalar(leaf, value),
    ) else {
        return;
    };
    let _ = scalar::write_bits(buf, bp, bit_position, bits, leaf.is_big_endian(), raw);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An `A_UNICODE2STRING` default names a TEXTTABLE option, even when it
    /// looks like a number — `"100"` is the label of a scale, not decimal 100.
    #[test]
    fn a_numeric_looking_default_is_resolved_as_a_label() {
        let s: Structure = serde_json::from_value(serde_json::json!({
            "long_name": "t",
            "byte_size": 1,
            "parameters": [{
                "long_name": "level",
                "byte_position": 0,
                "bit_position": 0,
                "parameter_type": "VALUE",
                "default_value": { "data_type": "A_UNICODE2STRING", "value": "100" },
                "dop": {
                    "type": "DOP",
                    "coded_base_data_type": "A_UINT32",
                    "diag_coded_type": "STANDARD-LENGTH-TYPE",
                    "bit_length": 8,
                    "endianness": "big",
                    "physical_base_data_type": "A-UNICODE2STRING",
                    "compu_category": "TEXTTABLE",
                    "compu_scales": [
                        { "lower_limit": 3, "upper_limit": 3, "long_name": "100" },
                        { "lower_limit": 4, "upper_limit": 4, "long_name": "50" }
                    ]
                }
            }]
        }))
        .unwrap();
        assert_eq!(synth_structure(&s), vec![3]);
    }

    #[test]
    fn fixed_structure_uses_byte_size() {
        let json = serde_json::json!({
            "long_name": "s",
            "byte_size": 4,
            "parameters": []
        });
        let s: Structure = serde_json::from_value(json).unwrap();
        assert_eq!(synth_structure(&s).len(), 4);
    }

    #[test]
    fn coded_const_default_is_packed() {
        // A 24-bit big-endian CODED-CONST with constant 0x40_00_00.
        let json = serde_json::json!({
            "long_name": "s",
            "byte_size": 3,
            "parameters": [{
                "long_name": "opt",
                "byte_position": 0,
                "bit_position": 0,
                "parameter_type": "CODED-CONST",
                "constant": { "data_type": "A_UINT32", "value": 0x400000u32 },
                "dop": {
                    "type": "DOP",
                    "coded_base_data_type": "A_UINT32",
                    "diag_coded_type": "STANDARD-LENGTH-TYPE",
                    "bit_length": 24,
                    "endianness": "big",
                    "physical_base_data_type": "A_UINT32",
                    "compu_category": "IDENTICAL"
                }
            }]
        });
        let s: Structure = serde_json::from_value(json).unwrap();
        assert_eq!(synth_structure(&s), vec![0x40, 0x00, 0x00]);
    }

    #[test]
    fn length_grows_to_cover_a_late_parameter() {
        // No byte_size, but a u16 parameter at byte 6 → buffer must be 8.
        let json = serde_json::json!({
            "long_name": "s",
            "parameters": [{
                "long_name": "v",
                "byte_position": 6,
                "bit_position": 0,
                "parameter_type": "VALUE",
                "dop": {
                    "type": "DOP",
                    "coded_base_data_type": "A_UINT32",
                    "diag_coded_type": "STANDARD-LENGTH-TYPE",
                    "bit_length": 16,
                    "endianness": "big",
                    "physical_base_data_type": "A_UINT32",
                    "compu_category": "IDENTICAL"
                }
            }]
        });
        let s: Structure = serde_json::from_value(json).unwrap();
        let buf = synth_structure(&s);
        assert_eq!(buf.len(), 8);
        assert!(buf.iter().all(|&b| b == 0));
    }

    #[test]
    fn variable_length_leaf_gets_sample_room() {
        // A MIN-MAX-LENGTH byte field (no bit_length) at byte 0.
        let json = serde_json::json!({
            "long_name": "s",
            "parameters": [{
                "long_name": "blob",
                "byte_position": 0,
                "bit_position": 0,
                "parameter_type": "VALUE",
                "dop": {
                    "type": "DOP",
                    "coded_base_data_type": "A_BYTEFIELD",
                    "diag_coded_type": "MIN-MAX-LENGTH-TYPE",
                    "endianness": "big",
                    "physical_base_data_type": "A_BYTEFIELD",
                    "compu_category": "IDENTICAL"
                }
            }]
        });
        let s: Structure = serde_json::from_value(json).unwrap();
        assert_eq!(synth_structure(&s).len(), SAMPLE_VAR_LEN);
    }
}
