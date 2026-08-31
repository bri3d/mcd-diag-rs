//! Native reader for the PBL (Peter Graf's "Program Base Library") `.key`
//! index format — a pure-Rust replacement for the `pblKf*` FFI.
//!
//! # On-disk format
//!
//! A `.key` file is a flat array of fixed **4096-byte blocks**. Every block
//! starts with a 13-byte header:
//!
//! | bytes | field      | meaning                                           |
//! |-------|------------|---------------------------------------------------|
//! | 0     | `level`    | `0` = leaf, `>0` = index node, `0xFF` = data block |
//! | 1..5  | `nblock`   | big-endian u32 — next sibling block, `0` = none    |
//! | 5..9  | `pblock`   | big-endian u32 — previous sibling block            |
//! | 9..11 | `nentries` | big-endian u16 — number of items                   |
//! | 11..13| `free`     | big-endian u16 — first free byte (unused here)     |
//!
//! Block 0 is the B-tree root; block 1 is a `level == 0xFF` data block (unused
//! by index files); the rest are tree nodes. Items grow up from offset 13; an
//! **item-offset table** of `nentries` big-endian u16s grows down from the end
//! of the block — entry `i` lives at `data[4096 - 2*(i+1)]` and holds the
//! byte offset of item `i`.
//!
//! Each item is `[keylen:u8] [keycommon:u8] [varint] [key-suffix] [data]`.
//! Keys are **prefix-compressed**: `keycommon` is the number of leading bytes
//! shared with the previous item in the same block, so the stored suffix is
//! `keylen - keycommon` bytes. For an index node the varint is the child block
//! number and there is no inline data; for a leaf it is `datalen` and the
//! record bytes follow the key (inline while `datalen < 0x401`).
//!
//! The very first leaf carries a synthetic `keylen == 0` record holding the
//! string `"1.00 Peter's B Tree"` — PBL's format marker, skipped here.
//!
//! # Traversal
//!
//! Leaves are chained left-to-right by `nblock`. [`KeyFile::open`] descends
//! from the root to the leftmost leaf (following each node's first item) and
//! then walks the `nblock` chain, materialising every `hash -> Locator`
//! record. Parsing touches only the mapped file bytes — no global state, no
//! locking, fully reentrant.

use std::collections::HashMap;
use std::path::Path;

use crate::error::{PblError, Result};
use crate::locator::Locator;

const BLOCK_SIZE: usize = 4096;
/// `level(1) + nblock(4) + pblock(4) + nentries(2) + free(2)`.
const HEADER_SIZE: usize = 13;
/// PBL spills records with `datalen >= MAX_INLINE` into separate `0xFF` data
/// blocks. Index files never reach it — a [`Locator`] is at most 12 bytes.
const MAX_INLINE: u32 = 0x401;

/// A fully-materialized PBL key file: every `hash -> Locator` record.
///
/// The whole index is parsed once on [`open`](KeyFile::open), so lookups are
/// pure `HashMap` accesses.
pub struct KeyFile {
    records: HashMap<u32, Locator>,
}

impl KeyFile {
    /// Read and parse `key_path` in full.
    pub fn open(key_path: &Path) -> Result<KeyFile> {
        let bytes = std::fs::read(key_path).map_err(|e| PblError::Io {
            path: key_path.to_path_buf(),
            source: e,
        })?;
        Ok(KeyFile {
            records: Parser::new(key_path, &bytes)?.read_all()?,
        })
    }

    pub fn get(&self, hash: u32) -> Option<Locator> {
        self.records.get(&hash).copied()
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Iterate `(hash, locator)` for every record, in arbitrary order.
    pub fn iter(&self) -> impl Iterator<Item = (u32, Locator)> + '_ {
        self.records.iter().map(|(&h, &l)| (h, l))
    }
}

/// A single parsed block header plus a borrow of its raw 4096 bytes.
struct Block<'a> {
    data: &'a [u8],
    level: u8,
    nblock: u32,
    nentries: usize,
}

impl<'a> Block<'a> {
    /// Byte offset of item `i`, read from the item-offset table at the block
    /// tail. Caller guarantees `i < nentries`.
    fn item_offset(&self, i: usize) -> usize {
        let pos = BLOCK_SIZE - 2 * (i + 1);
        u16::from_be_bytes([self.data[pos], self.data[pos + 1]]) as usize
    }
}

/// Reads a `.key` file's B-tree into a `hash -> Locator` map.
struct Parser<'a> {
    path: &'a Path,
    bytes: &'a [u8],
    block_count: usize,
}

impl<'a> Parser<'a> {
    fn new(path: &'a Path, bytes: &'a [u8]) -> Result<Parser<'a>> {
        if bytes.is_empty() || !bytes.len().is_multiple_of(BLOCK_SIZE) {
            return Err(PblError::BadKeyFile {
                path: path.to_path_buf(),
                reason: format!(
                    "size {} is not a non-zero multiple of {BLOCK_SIZE}",
                    bytes.len()
                ),
            });
        }
        Ok(Parser {
            path,
            bytes,
            block_count: bytes.len() / BLOCK_SIZE,
        })
    }

    fn bad(&self, reason: impl Into<String>) -> PblError {
        PblError::BadKeyFile {
            path: self.path.to_path_buf(),
            reason: reason.into(),
        }
    }

    /// Parse the header of block `n`.
    fn block(&self, n: u32) -> Result<Block<'a>> {
        let n = n as usize;
        if n >= self.block_count {
            return Err(self.bad(format!(
                "block {n} out of range ({} blocks)",
                self.block_count
            )));
        }
        let data = &self.bytes[n * BLOCK_SIZE..(n + 1) * BLOCK_SIZE];
        let nentries = u16::from_be_bytes([data[9], data[10]]) as usize;
        // The item-offset table (2 bytes per entry) grows down from the block
        // end and must not collide with the header.
        if HEADER_SIZE + nentries * 2 > BLOCK_SIZE {
            return Err(self.bad(format!("block {n} claims {nentries} entries — too many")));
        }
        Ok(Block {
            data,
            level: data[0],
            nblock: u32::from_be_bytes([data[1], data[2], data[3], data[4]]),
            nentries,
        })
    }

    /// Descend from the root (block 0) to the leftmost leaf, then walk the
    /// `nblock` leaf chain collecting every record.
    fn read_all(&self) -> Result<HashMap<u32, Locator>> {
        // Descend: at each index node follow item 0 (the leftmost child).
        let mut node = self.block(0)?;
        for _ in 0..=self.block_count {
            if node.level == 0 {
                break;
            }
            node = self.block(self.first_child(&node)?)?;
        }
        if node.level != 0 {
            return Err(self.bad("index tree has no leaf — cycle or bad root"));
        }

        // Walk the leaf chain. Leaves are linked left-to-right by `nblock`;
        // the chain's only non-leaf member is the trailing `0xFF` data block,
        // which a single-leaf tree points at — empty blocks are skipped, like
        // `pblKfGetRel` does. The bound also guards against an `nblock` cycle.
        let mut records = HashMap::new();
        for _ in 0..self.block_count {
            if node.nentries != 0 {
                if node.level != 0 {
                    return Err(self.bad("leaf chain entered a populated non-leaf block"));
                }
                self.read_leaf(&node, &mut records)?;
            }
            if node.nblock == 0 {
                return Ok(records);
            }
            node = self.block(node.nblock)?;
        }
        Err(self.bad("leaf chain longer than block count — cycle?"))
    }

    /// Child block number referenced by an index node's first item.
    fn first_child(&self, block: &Block) -> Result<u32> {
        if block.level == 0xff {
            return Err(self.bad("descent reached a data block (level 0xFF)"));
        }
        if block.nentries == 0 {
            return Err(self.bad("index node has no entries"));
        }
        let off = self.item_start(block, 0)?;
        // Index item: [keylen:u8] [keycommon:u8] [child-block: varint] [...].
        let (child, _) = self
            .varint(&block.data[off + 2..])
            .ok_or_else(|| self.bad("truncated child pointer in index node"))?;
        Ok(child)
    }

    /// Parse every item of a leaf, reconstructing prefix-compressed keys.
    fn read_leaf(&self, block: &Block, records: &mut HashMap<u32, Locator>) -> Result<()> {
        let mut prev_key: Vec<u8> = Vec::new();
        for i in 0..block.nentries {
            let off = self.item_start(block, i)?;
            let d = block.data;
            let keylen = d[off] as usize;
            let keycommon = d[off + 1] as usize;
            if keycommon > keylen {
                return Err(self.bad("item keycommon exceeds keylen"));
            }
            if keycommon > prev_key.len() {
                return Err(self.bad("item keycommon exceeds previous key length"));
            }
            let (datalen, varlen) = self
                .varint(&d[off + 2..])
                .ok_or_else(|| self.bad("truncated record length in leaf item"))?;

            // [keylen] [keycommon] [varint] [key-suffix] [data]
            let key_start = off + 2 + varlen;
            let key_end = key_start + (keylen - keycommon);
            let data_end = key_end + datalen as usize;
            if datalen >= MAX_INLINE {
                return Err(self.bad("leaf record is not stored inline — not an index file"));
            }
            if data_end > BLOCK_SIZE {
                return Err(self.bad("leaf item runs past block end"));
            }

            let mut key = Vec::with_capacity(keylen);
            key.extend_from_slice(&prev_key[..keycommon]);
            key.extend_from_slice(&d[key_start..key_end]);

            // A zero-length key is PBL's `"1.00 Peter's B Tree"` format marker,
            // not a real record — skip it but keep it as the prefix base.
            if !key.is_empty() {
                if key.len() != 4 {
                    return Err(PblError::BadKeyLength(key.len()));
                }
                let hash = u32::from_le_bytes([key[0], key[1], key[2], key[3]]);
                // `pblKfRead` caps the copy at the 12-byte locator buffer.
                let data = &d[key_end..data_end.min(key_end + 12)];
                records.insert(hash, Locator::parse(data)?);
            }
            prev_key = key;
        }
        Ok(())
    }

    /// Validated start offset of item `i` within `block`.
    fn item_start(&self, block: &Block, i: usize) -> Result<usize> {
        let off = block.item_offset(i);
        // Need at least keylen + keycommon + a one-byte varint.
        if !(HEADER_SIZE..BLOCK_SIZE - 2).contains(&off) {
            return Err(self.bad(format!("item {i} offset {off} out of range")));
        }
        Ok(off)
    }

    /// Decode a PBL variable-length integer. The high bits of the first byte
    /// give the encoded width (1–5 bytes); the value is big-endian. Returns
    /// `(value, encoded_len)`, or `None` if `buf` is too short.
    fn varint(&self, buf: &[u8]) -> Option<(u32, usize)> {
        let b0 = *buf.first()?;
        let (len, value) = if b0 & 0x80 == 0 {
            (1, u32::from(b0))
        } else if b0 & 0x40 == 0 {
            (2, (u32::from(b0 & 0x3f) << 8) | u32::from(*buf.get(1)?))
        } else if b0 & 0x20 == 0 {
            (
                3,
                (u32::from(b0 & 0x1f) << 16)
                    | (u32::from(*buf.get(1)?) << 8)
                    | u32::from(*buf.get(2)?),
            )
        } else if b0 & 0x10 == 0 {
            (
                4,
                (u32::from(b0 & 0x0f) << 24)
                    | (u32::from(*buf.get(1)?) << 16)
                    | (u32::from(*buf.get(2)?) << 8)
                    | u32::from(*buf.get(3)?),
            )
        } else {
            (
                5,
                u32::from_be_bytes([*buf.get(1)?, *buf.get(2)?, *buf.get(3)?, *buf.get(4)?]),
            )
        };
        Some((value, len))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn p() -> Parser<'static> {
        Parser {
            path: Path::new("x"),
            bytes: &[],
            block_count: 0,
        }
    }

    #[test]
    fn varint_widths() {
        let p = p();
        // 1-byte: high bit clear.
        assert_eq!(p.varint(&[0x14]), Some((20, 1)));
        assert_eq!(p.varint(&[0x7f]), Some((0x7f, 1)));
        // 2-byte: 0b10xx_xxxx.
        assert_eq!(p.varint(&[0x80, 0x00]), Some((0, 2)));
        assert_eq!(p.varint(&[0xbf, 0xff]), Some((0x3fff, 2)));
        // 3- and 4-byte forms.
        assert_eq!(p.varint(&[0xc1, 0x02, 0x03]), Some((0x010203, 3)));
        assert_eq!(p.varint(&[0xe1, 0x02, 0x03, 0x04]), Some((0x01020304, 4)));
        // 5-byte: full big-endian u32 follows.
        assert_eq!(
            p.varint(&[0xf0, 0xde, 0xad, 0xbe, 0xef]),
            Some((0xdead_beef, 5))
        );
        // Truncated input.
        assert_eq!(p.varint(&[]), None);
        assert_eq!(p.varint(&[0x80]), None);
        assert_eq!(p.varint(&[0xf0, 0x01]), None);
    }
}
