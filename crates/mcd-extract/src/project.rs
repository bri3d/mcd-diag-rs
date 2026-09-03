//! `Project` — a project directory with its string pools and every pool
//! pre-opened. Immutable after `Project::open` (`Send + Sync`), so one shared
//! `&Project` drives parallel extraction with lock-free lookups.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use mcd_objects::Value;
use mcd_pbl::Pool;
use mcd_strings::StringStorage;

use crate::error::{ExtractError, Result};
use crate::table_refs::map_entry;

pub struct Project {
    strings: Arc<StringStorage>,
    pools: HashMap<String, Pool>,
}

impl Project {
    /// Open a project directory: load its string pools and every `.db`/`.key`
    /// pool pair in the directory.
    pub fn open(dir: impl Into<PathBuf>) -> Result<Project> {
        let dir = dir.into();
        let strings = Arc::new(StringStorage::load(&dir)?);
        let io = |source| ExtractError::Io {
            path: dir.clone(),
            source,
        };

        let mut pools = HashMap::new();
        for entry in std::fs::read_dir(&dir).map_err(io)? {
            let path = entry.map_err(io)?.path();
            if path.extension().is_some_and(|x| x == "db") {
                let pool_id = path.file_stem().unwrap().to_string_lossy().into_owned();
                let pool = Pool::open(&dir, &pool_id)?;
                pools.insert(pool_id, pool);
            }
        }
        Ok(Project { strings, pools })
    }

    /// Every pool id in the project directory, unordered.
    pub fn pool_ids(&self) -> impl Iterator<Item = &str> {
        self.pools.keys().map(String::as_str)
    }

    /// Parse **every** object of one pool — for pools whose objects have
    /// generated ids (the vehicle-information pool). Small pools only.
    /// Objects that fail to parse are skipped.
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
    pub fn load_dop_without_pool_id(&self, layers: &[&Value], reference: &Value) -> Result<Value> {
        let (pool_id, object_id) = decode_reference(reference)?;
        if let Some(pool_id) = pool_id {
            return self.load_object_by_id(pool_id, object_id);
        }
        layers
            .iter()
            .find_map(|layer| map_entry(layer, "dop_refs_map", object_id))
            .map(|reference| self.load_object_by_reference(reference))
            .unwrap_or_else(|| {
                Err(ExtractError::parse(format!(
                    "could not find DOP reference: {object_id}"
                )))
            })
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
