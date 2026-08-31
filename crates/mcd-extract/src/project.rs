//! `Project` — the `ObjectLoader` equivalent: a project directory with its
//! string pools and every pool pre-opened.
//!
//! All of a project's pools are opened up front in `Project::open`, so the
//! struct is fully immutable afterwards (`Send + Sync`, no interior
//! mutability). Object lookup is then a lock-free `HashMap` read — a single
//! shared `&Project` drives fully parallel extraction with zero contention.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mcd_objects::Value;
use mcd_pbl::Pool;
use mcd_strings::StringStorage;

use crate::error::{ExtractError, Result};

pub struct Project {
    dir: PathBuf,
    strings: Arc<StringStorage>,
    pools: HashMap<String, Pool>,
}

impl Project {
    /// Open a project directory: load its string pools and every `.db`/`.key`
    /// pool pair in the directory.
    pub fn open(dir: impl Into<PathBuf>) -> Result<Project> {
        let dir = dir.into();
        let strings = Arc::new(StringStorage::load(&dir)?);

        let entries = std::fs::read_dir(&dir).map_err(|e| ExtractError::Io {
            path: dir.clone(),
            source: e,
        })?;
        let mut pools = HashMap::new();
        for entry in entries {
            let path = entry
                .map_err(|e| ExtractError::Io {
                    path: dir.clone(),
                    source: e,
                })?
                .path();
            if path.extension().is_some_and(|x| x == "db") {
                let pool_id = path.file_stem().unwrap().to_string_lossy().into_owned();
                let pool = Pool::open(&dir, &pool_id)?;
                pools.insert(pool_id, pool);
            }
        }
        Ok(Project {
            dir,
            strings,
            pools,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn strings(&self) -> &StringStorage {
        &self.strings
    }

    /// Every pool id in the project directory, unordered.
    pub fn pool_ids(&self) -> impl Iterator<Item = &str> {
        self.pools.keys().map(String::as_str)
    }

    /// Load and parse **every** object of one pool.
    ///
    /// Object-by-name lookup ([`Project::load_object_by_id`]) is the normal
    /// path; this exists for pools whose contents are not addressable by a
    /// known name — the vehicle-information pool, whose logical links carry
    /// generated `object_XXXXXXXX` ids. Only use it on small pools: it
    /// decompresses and parses the lot. Objects that fail to parse are
    /// skipped rather than failing the pool.
    pub fn load_pool_objects(&self, pool_id: &str) -> Result<Vec<Value>> {
        let pool = self.pool(pool_id)?;
        let mut out = Vec::with_capacity(pool.len());
        for (hash, bytes) in pool.objects() {
            let bytes = match bytes {
                Ok(b) => b,
                Err(e) => {
                    tracing::debug!("{pool_id}: object {hash:08X} decompress failed: {e}");
                    continue;
                }
            };
            match mcd_objects::load_object(&bytes, &self.strings) {
                Ok(v) => out.push(v),
                Err(e) => tracing::debug!("{pool_id}: object {hash:08X} parse failed: {e}"),
            }
        }
        Ok(out)
    }

    fn pool(&self, pool_id: &str) -> Result<&Pool> {
        self.pools
            .get(pool_id)
            .ok_or_else(|| ExtractError::parse(format!("pool not found: {pool_id}")))
    }

    /// Load and parse an object by its pool id and ObjectID name.
    pub fn load_object_by_id(&self, pool_id: &str, object_id: &str) -> Result<Value> {
        let hash = self.strings.ascii_hash(object_id);
        let pool = self.pool(pool_id)?;
        let bytes = match pool.object(hash) {
            Some(result) => result?,
            None => {
                return Err(ExtractError::ObjectNotFound {
                    pool: pool_id.to_string(),
                    object: object_id.to_string(),
                })
            }
        };
        Ok(mcd_objects::load_object(&bytes, &self.strings)?)
    }

    /// Load an object from a `{pool_id, object_id}` reference value.
    pub fn load_object_by_reference(&self, reference: &Value) -> Result<Value> {
        let (pool_id, object_id) = decode_reference(reference)?;
        let pool_id = pool_id.ok_or_else(|| {
            ExtractError::parse(format!("reference to {object_id} has no pool_id"))
        })?;
        self.load_object_by_id(pool_id, object_id)
    }

    /// Resolve a DOP reference that may omit its pool id, by searching the
    /// `dop_refs_map` of each layer-data object in order.
    pub fn load_dop_without_pool_id(&self, layers: &[Value], reference: &Value) -> Result<Value> {
        let (pool_id, object_id) = decode_reference(reference)?;
        if let Some(pool_id) = pool_id {
            return self.load_object_by_id(pool_id, object_id);
        }
        for layer in layers {
            let Some(Value::List(map)) = layer.as_obj().and_then(|o| o.get("dop_refs_map")) else {
                continue;
            };
            for entry in map {
                let entry = match entry.as_obj() {
                    Some(e) => e,
                    None => continue,
                };
                if entry.get("map_key").and_then(Value::as_str) == Some(object_id) {
                    if let Some(reference) = entry.get("reference") {
                        return self.load_object_by_reference(reference);
                    }
                }
            }
        }
        Err(ExtractError::parse(format!(
            "could not find DOP reference: {object_id}"
        )))
    }
}

/// Extract `(pool_id, object_id)` from a reference object. `pool_id` is `None`
/// when the reference omits it (a PoolID-less DOP reference).
fn decode_reference(reference: &Value) -> Result<(Option<&str>, &str)> {
    let obj = reference
        .as_obj()
        .ok_or_else(|| ExtractError::parse("reference is not an object"))?;
    let object_id = obj
        .get("object_id")
        .and_then(Value::as_str)
        .ok_or_else(|| ExtractError::parse("reference has no object_id"))?;
    let pool_id = obj.get("pool_id").and_then(Value::as_str);
    Ok((pool_id, object_id))
}
