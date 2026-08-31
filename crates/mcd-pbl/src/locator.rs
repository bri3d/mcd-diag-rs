use crate::error::{PblError, Result};

/// A PBL record payload: where an object lives in the `.db` file and its sizes.
///
/// The on-disk record is 6, 8, or 12 bytes; the length selects the field
/// widths (all little-endian). `file_position` is always a `u32`; the two
/// sizes are `u8`/`u16`/`u32` — the smallest width that fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Locator {
    pub file_position: u32,
    pub compressed_size: u32,
    pub decompressed_size: u32,
}

impl Locator {
    pub fn parse(data: &[u8]) -> Result<Locator> {
        let u32_at = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        match data.len() {
            6 => Ok(Locator {
                file_position: u32_at(&data[0..4]),
                compressed_size: data[4] as u32,
                decompressed_size: data[5] as u32,
            }),
            8 => Ok(Locator {
                file_position: u32_at(&data[0..4]),
                compressed_size: u16::from_le_bytes([data[4], data[5]]) as u32,
                decompressed_size: u16::from_le_bytes([data[6], data[7]]) as u32,
            }),
            12 => Ok(Locator {
                file_position: u32_at(&data[0..4]),
                compressed_size: u32_at(&data[4..8]),
                decompressed_size: u32_at(&data[8..12]),
            }),
            n => Err(PblError::BadLocatorLength(n)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_widths() {
        assert_eq!(
            Locator::parse(&[0x10, 0, 0, 0, 0x20, 0x30]).unwrap(),
            Locator {
                file_position: 0x10,
                compressed_size: 0x20,
                decompressed_size: 0x30
            }
        );
        assert_eq!(
            Locator::parse(&[1, 0, 0, 0, 2, 1, 3, 1]).unwrap(),
            Locator {
                file_position: 1,
                compressed_size: 0x102,
                decompressed_size: 0x103
            }
        );
        assert!(matches!(
            Locator::parse(&[0; 7]),
            Err(PblError::BadLocatorLength(7))
        ));
    }
}
