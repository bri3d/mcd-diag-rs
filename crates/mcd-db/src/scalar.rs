//! Scalar primitives shared by [`crate::codec`], [`crate::encode`] and
//! [`crate::synth`]: coercion of database constants, and bit-level field
//! read/write.
//!
//! Aggregate *sizing* is deliberately not shared — `encode` grows its buffer
//! as variable-length values are written, `synth` must reserve space up front
//! — so only the fixed-width leaf arithmetic lives here ([`leaf_end`]).

use crate::model::{Dop, LeafDop, Parameter};

// ─── Database constants ─────────────────────────────────────────────────────

/// Coerce a database constant to its coded bit pattern.
///
/// Numeric coded values (`A_UINT32` etc.) arrive as JSON numbers. An
/// `A_BYTEFIELD` coded value — e.g. the 24-bit "VW Common Control State"
/// TEXTTABLE, whose options are `"000000"` / `"FFFFFF"` — is emitted by the
/// extractor's `bytes_hex` as a separator-free hex *string*. Every string
/// that reaches here is therefore hex (a bare `"FFFFFF"` is not a decimal
/// number), with an optional `0x` prefix.
pub fn json_u64(v: &serde_json::Value) -> Option<u64> {
    if let Some(n) = v.as_u64() {
        return Some(n);
    }
    if let Some(i) = v.as_i64() {
        return Some(i as u64);
    }
    hex_str(v)
}

/// [`json_u64`] as a signed value, with a float fallback for limits the
/// database declares as reals.
pub fn json_i64(v: &serde_json::Value) -> Option<i64> {
    if let Some(i) = v.as_i64() {
        return Some(i);
    }
    if let Some(u) = v.as_u64() {
        return Some(u as i64);
    }
    if let Some(f) = v.as_f64() {
        return Some(f as i64);
    }
    hex_str(v).map(|u| u as i64)
}

fn hex_str(v: &serde_json::Value) -> Option<u64> {
    let s = v.as_str()?.trim();
    let hex = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    u64::from_str_radix(hex, 16).ok()
}

// ─── Bit fields ─────────────────────────────────────────────────────────────

/// Read the `bits`-wide field at `byte_pos` / `bit_pos` out of `data`.
///
/// `bit_pos` is the LSB offset within the assembled value — how the MWB dumps
/// use it for sub-byte fields (verified against their `bit_mask` values: a
/// 1-bit field at `bit_pos` 4 with mask `0x01` means "bit 4, LSB-first").
/// Byte-aligned fields always have `bit_pos` 0.
pub fn read_bits(
    data: &[u8],
    byte_pos: usize,
    bit_pos: u32,
    bits: u32,
    big_endian: bool,
) -> Result<u64, String> {
    let region = region(data.len(), byte_pos, bit_pos, bits)?;
    let slice = &data[region.clone()];
    let raw = if big_endian {
        slice.iter().fold(0u64, |acc, &b| (acc << 8) | b as u64)
    } else {
        slice
            .iter()
            .rev()
            .fold(0u64, |acc, &b| (acc << 8) | b as u64)
    };
    Ok((raw >> bit_pos) & mask(bits))
}

/// OR the `bits`-wide `value` into `buf` at `byte_pos` / `bit_pos`.
///
/// ORs rather than assigns, so RESERVED bits sharing the region stay zero.
pub fn write_bits(
    buf: &mut [u8],
    byte_pos: usize,
    bit_pos: u32,
    bits: u32,
    big_endian: bool,
    value: u64,
) -> Result<(), String> {
    let region = region(buf.len(), byte_pos, bit_pos, bits)?;
    let nbytes = region.len();
    let v = (value & mask(bits)) << bit_pos;
    for (i, byte) in buf[region].iter_mut().enumerate() {
        let shift = if big_endian {
            (nbytes - 1 - i) * 8
        } else {
            i * 8
        };
        *byte |= ((v >> shift) & 0xFF) as u8;
    }
    Ok(())
}

/// The byte range a field occupies, bounds-checked against `len`.
fn region(
    len: usize,
    byte_pos: usize,
    bit_pos: u32,
    bits: u32,
) -> Result<std::ops::Range<usize>, String> {
    if bits == 0 || bits > 64 {
        return Err(format!("invalid bit_length {bits}"));
    }
    let end = byte_pos + (bit_pos as usize + bits as usize).div_ceil(8);
    if end > len {
        return Err(format!(
            "out of range: need bytes {byte_pos}..{end}, payload is {len}"
        ));
    }
    Ok(byte_pos..end)
}

fn mask(bits: u32) -> u64 {
    if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    }
}

// ─── Leaf geometry ──────────────────────────────────────────────────────────

/// The leaf DOP of a parameter, if it has one.
pub fn leaf_of(p: &Parameter) -> Option<&LeafDop> {
    match &p.dop {
        Some(Dop::Leaf(l)) => Some(l),
        _ => None,
    }
}

/// Exclusive end byte of a fixed-width leaf parameter — `None` when it has no
/// leaf DOP or no fixed `bit_length` (a variable-length field, whose extent
/// only the caller knows).
pub fn leaf_end(p: &Parameter) -> Option<usize> {
    let bits = leaf_of(p)?.bit_length?;
    let bp = p.byte_position.unwrap_or(0) as usize;
    Some(bp + (p.bit_position as usize + bits as usize).div_ceil(8))
}

/// Read the coded integer a fixed-width leaf parameter holds in `buf`.
pub fn read_param(buf: &[u8], p: &Parameter) -> Option<u64> {
    let leaf = leaf_of(p)?;
    read_bits(
        buf,
        p.byte_position? as usize,
        p.bit_position,
        leaf.bit_length?,
        leaf.is_big_endian(),
    )
    .ok()
}

/// Pack `value` into `buf` at a fixed-width leaf parameter's position.
pub fn write_param(buf: &mut [u8], p: &Parameter, value: u64) -> Result<(), String> {
    let leaf = leaf_of(p).ok_or("parameter has no leaf DOP")?;
    let bits = leaf.bit_length.ok_or("missing bit_length")?;
    write_bits(
        buf,
        p.byte_position.unwrap_or(0) as usize,
        p.bit_position,
        bits,
        leaf.is_big_endian(),
        value,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hex_strings_and_numbers_coerce_alike() {
        assert_eq!(json_u64(&json!(255)), Some(255));
        // The extractor's separator-free A_BYTEFIELD form — not a decimal.
        assert_eq!(json_u64(&json!("FFFFFF")), Some(0xFF_FFFF));
        assert_eq!(json_u64(&json!("0x1A")), Some(0x1A));
        assert_eq!(json_u64(&json!(null)), None);
        assert_eq!(json_i64(&json!(-5)), Some(-5));
        assert_eq!(json_i64(&json!(2.75)), Some(2));
        assert_eq!(json_i64(&json!("10")), Some(0x10));
    }

    #[test]
    fn bits_round_trip_in_both_endiannesses() {
        for be in [true, false] {
            let mut buf = vec![0u8; 4];
            write_bits(&mut buf, 1, 0, 16, be, 0xBEEF).unwrap();
            assert_eq!(read_bits(&buf, 1, 0, 16, be).unwrap(), 0xBEEF);
        }
    }

    #[test]
    fn sub_byte_fields_share_a_byte_without_clobbering() {
        let mut buf = vec![0u8; 1];
        write_bits(&mut buf, 0, 0, 4, true, 0x5).unwrap();
        write_bits(&mut buf, 0, 4, 4, true, 0xA).unwrap();
        assert_eq!(buf[0], 0xA5);
        assert_eq!(read_bits(&buf, 0, 4, 4, true).unwrap(), 0xA);
    }

    #[test]
    fn out_of_range_is_an_error_both_ways() {
        assert!(read_bits(&[0u8; 1], 0, 0, 16, true).is_err());
        assert!(write_bits(&mut [0u8; 1], 0, 0, 16, true, 0).is_err());
        assert!(read_bits(&[0u8; 16], 0, 0, 65, true).is_err());
    }
}
