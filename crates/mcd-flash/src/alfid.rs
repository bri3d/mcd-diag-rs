//! Address and length format identifiers.
//!
//! A session's `ALFID` security carries one byte per operation. Each byte
//! splits into nibbles: high = number of length bytes, low = number of address
//! bytes.
//!
//! ```text
//! alfid[0]   eraseMemory      RoutineControl 0xFF00
//! alfid[1]   requestDownload  service 0x34
//! alfid[2]   checkMemory      RoutineControl 0x0202  (VW80126 < 2.0.0 only)
//! ```
//!
//! At VW80126 2.0.0 and above the array is two bytes and checkMemory takes an
//! opaque record with no address or length, so its formats are zero.

use crate::error::FlashError;
use crate::version::SpecVersion;

/// How many bytes an address and a length occupy in one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FormatId {
    /// ALFID low nibble.
    pub address_bytes: u8,
    /// ALFID high nibble.
    pub length_bytes: u8,
}

impl FormatId {
    pub const fn from_byte(b: u8) -> Self {
        Self {
            address_bytes: b & 0x0F,
            length_bytes: (b >> 4) & 0x0F,
        }
    }

    /// The byte that goes on the wire ahead of the address.
    pub const fn to_byte(self) -> u8 {
        ((self.length_bytes & 0x0F) << 4) | (self.address_bytes & 0x0F)
    }

    pub fn encode_address(self, value: u64) -> Vec<u8> {
        encode_be(value, self.address_bytes)
    }

    pub fn encode_length(self, value: u64) -> Vec<u8> {
        encode_be(value, self.length_bytes)
    }
}

/// Truncating big-endian encode to exactly `width` bytes. Width zero yields an
/// empty slice — eraseMemory carries no length.
fn encode_be(value: u64, width: u8) -> Vec<u8> {
    let width = width as usize;
    let full = value.to_be_bytes();
    if width >= full.len() {
        let mut out = vec![0u8; width - full.len()];
        out.extend_from_slice(&full);
        out
    } else {
        full[full.len() - width..].to_vec()
    }
}

/// The per-operation format identifiers of one flash session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Alfids {
    pub erase: FormatId,
    pub download: FormatId,
    /// Zeroed at VW80126 >= 2.0.0.
    pub check: FormatId,
    /// The version in force, after the inference in [`Alfids::parse`].
    pub effective_version: SpecVersion,
}

impl Alfids {
    /// Parses the `ALFID` byte field under a declared VW80126 version.
    ///
    /// At 2.0.0 and above two bytes are required and `check` is zeroed. Below
    /// 2.0.0 three bytes are expected, except that a two-byte field is taken
    /// as 2.0.0 and [`Alfids::effective_version`] is upgraded. Trailing bytes
    /// beyond the required count are ignored.
    pub fn parse(bytes: &[u8], declared: SpecVersion) -> Result<Self, FlashError> {
        let effective_version = if declared < SpecVersion::V2_0_0 && bytes.len() == 2 {
            SpecVersion::V2_0_0
        } else {
            declared
        };
        let modern = effective_version >= SpecVersion::V2_0_0;

        let need = if modern { 2 } else { 3 };
        if bytes.len() < need {
            return Err(FlashError::AlfidTooShort {
                got: bytes.len(),
                need,
                version: effective_version,
                bytes: hex::encode_upper(bytes),
            });
        }
        if bytes.len() > need {
            tracing::debug!(
                extra = hex::encode_upper(&bytes[need..]),
                "ignoring superfluous ALFID bytes"
            );
        }

        Ok(Self {
            erase: FormatId::from_byte(bytes[0]),
            download: FormatId::from_byte(bytes[1]),
            check: if modern {
                FormatId::default()
            } else {
                FormatId::from_byte(bytes[2])
            },
            effective_version,
        })
    }

    /// Whether checkMemory takes the opaque record rather than the addressed
    /// form.
    pub fn check_memory_is_v20(&self) -> bool {
        self.effective_version >= SpecVersion::V2_0_0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_nibbles() {
        let f = FormatId::from_byte(0x41);
        assert_eq!(f.address_bytes, 1);
        assert_eq!(f.length_bytes, 4);
        assert_eq!(f.to_byte(), 0x41);
    }

    #[test]
    fn legacy_three_byte_form() {
        let a = Alfids::parse(&[0x01, 0x41, 0x01], SpecVersion::V1_2_0).unwrap();
        assert_eq!(a.erase, FormatId::from_byte(0x01));
        assert_eq!(a.download, FormatId::from_byte(0x41));
        assert_eq!(a.check, FormatId::from_byte(0x01));
        assert_eq!(a.effective_version, SpecVersion::V1_2_0);
        assert!(!a.check_memory_is_v20());

        assert_eq!(a.erase.address_bytes, 1);
        assert_eq!(a.erase.length_bytes, 0);
        assert_eq!(a.download.address_bytes, 1);
        assert_eq!(a.download.length_bytes, 4);
    }

    #[test]
    fn modern_two_byte_form_zeroes_check() {
        let a = Alfids::parse(&[0x01, 0x41], SpecVersion::V2_0_0).unwrap();
        assert_eq!(a.check, FormatId::default());
        assert!(a.check_memory_is_v20());
    }

    #[test]
    fn two_bytes_under_a_legacy_declaration_upgrades_the_version() {
        let a = Alfids::parse(&[0x01, 0x41], SpecVersion::V1_2_0).unwrap();
        assert_eq!(a.effective_version, SpecVersion::V2_0_0);
        assert_eq!(a.check, FormatId::default());
    }

    #[test]
    fn superfluous_bytes_are_ignored_but_short_ones_are_fatal() {
        assert!(Alfids::parse(&[0x01, 0x41, 0x01, 0xFF], SpecVersion::V1_2_0).is_ok());
        assert!(Alfids::parse(&[0x01], SpecVersion::V2_0_0).is_err());
    }

    #[test]
    fn encodes_addresses_and_lengths_to_width() {
        let erase = FormatId::from_byte(0x01);
        assert_eq!(erase.encode_address(2), vec![0x02]);
        assert!(erase.encode_length(0x1234).is_empty());

        let download = FormatId::from_byte(0x41);
        assert_eq!(download.encode_address(1), vec![0x01]);
        assert_eq!(
            download.encode_length(1_048_320),
            vec![0x00, 0x0F, 0xFF, 0x00]
        );

        let wide = FormatId::from_byte(0x44);
        assert_eq!(
            wide.encode_address(0x8001C000),
            vec![0x80, 0x01, 0xC0, 0x00]
        );
        assert_eq!(wide.encode_length(0x20000), vec![0x00, 0x02, 0x00, 0x00]);
    }
}
