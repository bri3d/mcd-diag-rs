//! serde adapters that write hex strings in JSON and native values in a
//! binary format.

use serde::{Deserialize, Deserializer};

/// `0xNNN` / `0XNNN` / bare hex → integer.
fn parse_hex<T: TryFrom<u64>, E: serde::de::Error>(s: &str) -> Result<T, E> {
    let body = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    let wide = u64::from_str_radix(body, 16).map_err(E::custom)?;
    T::try_from(wide).map_err(|_| E::custom(format!("{s} out of range")))
}

fn de_hex<'de, T: TryFrom<u64>, D: Deserializer<'de>>(d: D) -> Result<T, D::Error> {
    parse_hex(&String::deserialize(d)?)
}

/// A CAN identifier: `"0x7E0"` in JSON, a native `u32` otherwise.
pub(crate) mod hex_u32 {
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
            super::de_hex(d)
        } else {
            u32::deserialize(d)
        }
    }
}

/// [`hex_u32`]'s 16-bit twin, for DoIP logical addresses (`"0x3076"`).
pub(crate) mod hex_u16 {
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
            super::de_hex(d)
        } else {
            u16::deserialize(d)
        }
    }
}

/// [`hex_u32`] for an optional id.
pub(crate) mod hex_u32_opt {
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
            Option::<String>::deserialize(d)?
                .map(|s| super::parse_hex(&s))
                .transpose()
        } else {
            Option::<u32>::deserialize(d)
        }
    }
}

/// An optional raw payload: `"14FFFFFF"` in JSON, plain bytes otherwise.
pub(crate) mod hex_bytes {
    use std::fmt::Write as _;

    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &Option<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        match (v, s.is_human_readable()) {
            (Some(bytes), true) => {
                let mut out = String::with_capacity(bytes.len() * 2);
                for b in bytes {
                    write!(out, "{b:02X}").expect("String write is infallible");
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
