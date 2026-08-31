use std::io::Read;
use std::path::Path;

use flate2::read::ZlibDecoder;

use crate::error::{PblError, Result};
use crate::keyfile::KeyFile;
use crate::locator::Locator;

/// An MCD pool: a `<pool_id>.key` index paired with its `<pool_id>.db` blob.
///
/// The `.db` file is read fully into memory on `open`; each object is then a
/// zlib stream sliced out by a `Locator` and decompressed on demand.
pub struct Pool {
    pool_id: String,
    key: KeyFile,
    db: Vec<u8>,
}

impl Pool {
    /// Open `<dir>/<pool_id>.key` and `<dir>/<pool_id>.db`.
    pub fn open(dir: &Path, pool_id: &str) -> Result<Pool> {
        let key = KeyFile::open(&dir.join(format!("{pool_id}.key")))?;
        let db_path = dir.join(format!("{pool_id}.db"));
        let db = std::fs::read(&db_path).map_err(|e| PblError::Io {
            path: db_path,
            source: e,
        })?;
        Ok(Pool {
            pool_id: pool_id.to_string(),
            key,
            db,
        })
    }

    pub fn pool_id(&self) -> &str {
        &self.pool_id
    }

    /// Number of objects in the pool.
    pub fn len(&self) -> usize {
        self.key.len()
    }

    pub fn is_empty(&self) -> bool {
        self.key.is_empty()
    }

    pub fn contains(&self, hash: u32) -> bool {
        self.key.get(hash).is_some()
    }

    /// Decompress the object with the given ObjectID hash, if present.
    pub fn object(&self, hash: u32) -> Option<Result<Vec<u8>>> {
        self.key.get(hash).map(|loc| self.object_at(&loc))
    }

    /// Decompress the object pointed at by `loc`.
    pub fn object_at(&self, loc: &Locator) -> Result<Vec<u8>> {
        let pos = loc.file_position as usize;
        let len = loc.compressed_size as usize;
        let end = pos.checked_add(len).filter(|&e| e <= self.db.len()).ok_or(
            PblError::LocatorOutOfRange {
                pos: pos as u64,
                len: len as u64,
                db_len: self.db.len(),
            },
        )?;

        let mut out = Vec::with_capacity(loc.decompressed_size as usize);
        ZlibDecoder::new(&self.db[pos..end])
            .read_to_end(&mut out)
            .map_err(|e| PblError::Decompress {
                pos: pos as u64,
                source: e,
            })?;
        if out.len() != loc.decompressed_size as usize {
            return Err(PblError::SizeMismatch {
                pos: pos as u64,
                got: out.len(),
                expected: loc.decompressed_size as usize,
            });
        }
        Ok(out)
    }

    /// Iterate every object as `(hash, decompressed-bytes-or-error)`.
    pub fn objects(&self) -> impl Iterator<Item = (u32, Result<Vec<u8>>)> + '_ {
        self.key.iter().map(|(h, loc)| (h, self.object_at(&loc)))
    }

    /// Iterate every ObjectID hash present in the pool.
    pub fn hashes(&self) -> impl Iterator<Item = u32> + '_ {
        self.key.iter().map(|(h, _)| h)
    }
}
