//! Per-BV CAN addressing (txid / rxid), resolved from the pre-extracted
//! `Routing/<platform>/routing.json` table.
//!
//! Each platform's `routing.json` lists every Base Variant's
//! `(CP_CanPhysReqId, CP_CanRespUSDTId)` pair — see [`RoutingTable`].  The
//! [`RoutingCache`] resolves a `(platform, bv)` pair to a [`CanAddresses`]
//! exactly once per process, falling back to [`ECM_DEFAULTS`] when the table
//! is missing or the BV isn't listed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use crate::decode::{decode, DecodeError, POSTCARD_EXT};
use crate::source::McdSource;

// `CanAddresses` and `RoutingTable` are the on-disk schema — re-exported here
// so the historical `crate::routing::*` / `mcd_db::*` paths keep
// resolving; the types themselves live in the shared `mcd-schema` crate.
pub use crate::model::{CanAddresses, DoIpAddressing, Protocol, RoutingTable};

/// Hard-coded default for any BV missing from the routing table — the engine
/// ECM addresses.  We warn when we fall back to this so the user sees it.
pub const ECM_DEFAULTS: CanAddresses = CanAddresses {
    tx: 0x7E0,
    rx: 0x7E8,
    protocol: Protocol::Uds,
    tp20: None,
    doip: None,
    func_tx: Some(0x700),
};

#[derive(Debug, thiserror::Error)]
pub enum RoutingError {
    #[error("I/O error reading {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("malformed routing table {path}: {source}")]
    Parse { path: String, source: DecodeError },
}

/// Construct the routing-table path for a platform.
///
/// Layout: `<mcd_root>/Routing/<platform>/routing.json`.
pub fn routing_json_path(mcd_root: &Path, platform: &str) -> PathBuf {
    mcd_root.join("Routing").join(platform).join("routing.json")
}

/// Load a platform's routing table from a data source (loose dir or packed
/// ZIP), preferring the binary form. `None` if absent or unparseable.
pub fn load_routing(source: &McdSource, platform: &str) -> Option<RoutingTable> {
    let rel = [
        format!("Routing/{platform}/routing.{POSTCARD_EXT}"),
        format!("Routing/{platform}/routing.json"),
    ]
    .into_iter()
    .find(|r| source.file_exists(r))?;
    let bytes = source.read(&rel).ok()?;
    decode::<RoutingTable>(&bytes, &rel).ok()
}

/// Load a [`RoutingTable`] from a `routing.*` file (JSON or postcard).
pub fn load_routing_table(path: &Path) -> Result<RoutingTable, RoutingError> {
    let display = path.display().to_string();
    let bytes = std::fs::read(path).map_err(|e| RoutingError::Io {
        path: display.clone(),
        source: e,
    })?;
    decode(&bytes, &display).map_err(|source| RoutingError::Parse {
        path: display,
        source,
    })
}

// ─── Cache ──────────────────────────────────────────────────────────────────

/// `(platform, bv)` → lazily-resolved addresses.  Each slot is its own
/// `OnceLock` so resolution runs exactly once per BV even under concurrent
/// connects, without holding the map lock across the lookup.
type RoutingEntries = HashMap<(String, String), Arc<OnceLock<CanAddresses>>>;

/// `platform` → lazily-loaded `Routing/<platform>/routing.json`, if present.
/// `None` once loaded means the file was absent or unparseable.
type TableEntries = HashMap<String, Arc<OnceLock<Option<RoutingTable>>>>;

/// Process-wide cache of `(platform, bv) → CanAddresses`.  Populated on first
/// connect for each BV, from the pre-extracted `Routing/` JSON.
#[derive(Default)]
pub struct RoutingCache {
    entries: Mutex<RoutingEntries>,
    tables: Mutex<TableEntries>,
}

impl RoutingCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Look up or resolve addresses for the given `(platform, bv)`.
    ///
    /// Reads the extracted `Routing/<platform>/routing.json`; on a miss we log
    /// a warning and store [`ECM_DEFAULTS`] so we don't re-resolve on every
    /// connect.
    pub fn get(&self, source: &McdSource, platform: &str, bv: &str) -> CanAddresses {
        let key = (platform.to_string(), bv.to_string());
        let slot = {
            let mut entries = self.entries.lock().unwrap();
            entries.entry(key).or_default().clone()
        };
        *slot.get_or_init(|| {
            if let Some(addr) = self.table_lookup(source, platform, bv) {
                tracing::info!(
                    platform,
                    bv,
                    tx = format_args!("0x{:03X}", addr.tx),
                    rx = format_args!("0x{:03X}", addr.rx),
                    "Resolved CAN addresses from Routing/ JSON"
                );
                return addr;
            }
            tracing::warn!(
                platform,
                bv,
                "No Routing/ entry for this BV; using ECM defaults"
            );
            ECM_DEFAULTS
        })
    }

    /// Look `bv` up in the platform's routing table, loading and caching the
    /// JSON on first use.  Returns `None` when the file is absent or the BV
    /// isn't listed — both legitimate fall-through cases.
    fn table_lookup(&self, source: &McdSource, platform: &str, bv: &str) -> Option<CanAddresses> {
        let slot = {
            let mut tables = self.tables.lock().unwrap();
            tables.entry(platform.to_string()).or_default().clone()
        };
        let table = slot.get_or_init(|| {
            // Prefer the packed binary table; fall back to JSON in a loose
            // `mcd-extract` output directory.
            let rel = [
                format!("Routing/{platform}/routing.{POSTCARD_EXT}"),
                format!("Routing/{platform}/routing.json"),
            ]
            .into_iter()
            .find(|r| source.file_exists(r))?;
            match source.read(&rel) {
                Ok(bytes) => match decode::<RoutingTable>(&bytes, &rel) {
                    Ok(t) => Some(t),
                    Err(e) => {
                        tracing::warn!(platform, "ignoring routing table: {e}");
                        None
                    }
                },
                Err(_) => None,
            }
        });
        table.as_ref()?.addresses.get(bv).copied()
    }
}

// ─── Tests ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn routing_table_json_roundtrips() {
        let mut table = RoutingTable {
            platform: "X".into(),
            ..Default::default()
        };
        table.addresses.insert(
            "BV_Foo".into(),
            CanAddresses {
                tx: 0x7E0,
                rx: 0x7E8,
                ..Default::default()
            },
        );
        let json = serde_json::to_string_pretty(&table).unwrap();
        // CAN IDs serialise as readable hex strings.
        assert!(json.contains("\"0x7E0\""), "expected hex string in {json}");
        let back: RoutingTable = serde_json::from_str(&json).unwrap();
        assert_eq!(
            back.addresses["BV_Foo"],
            CanAddresses {
                tx: 0x7E0,
                rx: 0x7E8,
                ..Default::default()
            }
        );
    }

    #[test]
    fn cache_resolves_from_routing_json() {
        let tmp = tempfile::tempdir().unwrap();
        let rdir = tmp.path().join("Routing").join("X");
        std::fs::create_dir_all(&rdir).unwrap();
        let table = RoutingTable {
            platform: "X".into(),
            addresses: BTreeMap::from([(
                "BV_Foo".to_string(),
                CanAddresses {
                    tx: 0x713,
                    rx: 0x77D,
                    ..Default::default()
                },
            )]),
            ..Default::default()
        };
        std::fs::write(
            rdir.join("routing.json"),
            serde_json::to_vec_pretty(&table).unwrap(),
        )
        .unwrap();

        let cache = RoutingCache::new();
        let source = McdSource::dir(tmp.path());
        assert_eq!(
            cache.get(&source, "X", "BV_Foo"),
            CanAddresses {
                tx: 0x713,
                rx: 0x77D,
                ..Default::default()
            }
        );
        // A BV absent from the table falls back to the ECM defaults.
        assert_eq!(cache.get(&source, "X", "BV_Missing"), ECM_DEFAULTS);
    }
}
