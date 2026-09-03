//! `DbStream` — a forward-consuming, little-endian reader over one
//! decompressed `.db` object.

use mcd_strings::{cp1252, utf16le, StringStorage};

use crate::error::{ObjError, Result};
use crate::value::Value;

pub struct DbStream<'s> {
    data: &'s [u8],
    pos: usize,
    strings: &'s StringStorage,
}

impl<'s> DbStream<'s> {
    pub fn new(data: &'s [u8], strings: &'s StringStorage) -> DbStream<'s> {
        DbStream {
            data,
            pos: 0,
            strings,
        }
    }

    /// Bytes not yet consumed.
    pub fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    /// A `width`-byte count, then that many items read by `item`.
    pub fn list<T: Into<Value>>(
        &mut self,
        width: usize,
        mut item: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<Value>> {
        let count = self.numeric(width, false)?;
        (0..count).map(|_| item(self).map(Into::into)).collect()
    }

    /// Read `n` raw bytes, advancing the cursor.
    pub fn read(&mut self, n: usize) -> Result<&'s [u8]> {
        let end = self.pos + n;
        if end > self.data.len() {
            return Err(ObjError::UnexpectedEof {
                pos: self.pos,
                need: n,
                len: self.data.len(),
            });
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    /// `loadNumericType(size, signed)` — 1/2/4-byte (un)signed integer.
    pub fn numeric(&mut self, size: usize, signed: bool) -> Result<i64> {
        let b = self.read(size)?;
        Ok(match (size, signed) {
            (1, false) => b[0] as i64,
            (1, true) => (b[0] as i8) as i64,
            (2, false) => u16::from_le_bytes([b[0], b[1]]) as i64,
            (2, true) => i16::from_le_bytes([b[0], b[1]]) as i64,
            (4, false) => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as i64,
            (4, true) => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as i64,
            _ => return Err(ObjError::BadNumericSize(size)),
        })
    }

    /// `loadOneByteType` / `loadEnumSmallRange` — one unsigned byte.
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.read(1)?[0])
    }

    /// `loadEnumMediumRange` — a little-endian `u16`.
    pub fn u16(&mut self) -> Result<u16> {
        let b = self.read(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    /// An unsigned 32-bit value (`loadNumericType(4)`).
    pub fn u32(&mut self) -> Result<u32> {
        Ok(self.numeric(4, false)? as u32)
    }

    /// `loadDoubleType` — IEEE-754 `f64`.
    pub fn f64(&mut self) -> Result<f64> {
        let b = self.read(8)?;
        Ok(f64::from_le_bytes(b.try_into().unwrap()))
    }

    /// IEEE-754 `f32` (used by `MCDValue`).
    pub fn f32(&mut self) -> Result<f32> {
        let b = self.read(4)?;
        Ok(f32::from_le_bytes(b.try_into().unwrap()))
    }

    /// `loadAsciiString` — a `u32` hash resolved against the ASCII pool.
    /// A `0` hash, or any hash not present, yields `None`.
    pub fn ascii_string(&mut self) -> Result<Option<String>> {
        let hash = self.u32()?;
        Ok(self.strings.ascii(hash).map(str::to_string))
    }

    /// `loadUnicodeString` — a `u32` hash resolved against the Unicode pool.
    pub fn unicode_string(&mut self) -> Result<Option<String>> {
        let hash = self.u32()?;
        Ok(self.strings.unicode(hash).map(str::to_string))
    }

    /// Length word of a native string: high bit set → the low 31 bits count
    /// units and the text follows inline; zero → absent; anything else is a
    /// pool hash, which is unsupported.
    fn native_len(&mut self) -> Result<Option<usize>> {
        match self.u32()? {
            0 => Ok(None),
            v if v & 0x8000_0000 != 0 => Ok(Some((v & 0x7FFF_FFFF) as usize)),
            _ => Err(ObjError::NativeStringHash),
        }
    }

    /// `loadNativeAsciiString` — an inline cp1252 string.
    pub fn native_ascii_string(&mut self) -> Result<Option<String>> {
        match self.native_len()? {
            Some(len) => Ok(Some(cp1252::decode(self.read(len)?))),
            None => Ok(None),
        }
    }

    /// `loadNativeUnicodeString` — an inline UTF-16LE string, counted in
    /// code units.
    pub fn native_unicode_string(&mut self) -> Result<Option<String>> {
        match self.native_len()? {
            Some(units) => Ok(Some(utf16le::decode(self.read(units * 2)?))),
            None => Ok(None),
        }
    }
}
