//! Per-BV CAN addressing from `Routing/<platform>/routing.*`. The
//! [`RoutingCache`] resolves each `(platform, bv)` once per process, falling
//! back to [`ECM_DEFAULTS`] when the table is missing or the BV unlisted.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex, OnceLock};

use crate::decode::{decode, POSTCARD_EXT};
use crate::source::McdSource;

pub use crate::model::{CanAddresses, DoIpAddressing, Protocol, RoutingTable};

/// Engine ECM addresses, used (with a warning) for any BV the table lacks.
pub const ECM_DEFAULTS: CanAddresses = CanAddresses {
    tx: 0x7E0,
    rx: 0x7E8,
    protocol: Protocol::Uds,
    tp20: None,
    doip: None,
    func_tx: Some(0x700),
};

/// Load a platform's routing table from a data source (loose dir or packed
/// ZIP), preferring the binary form. `None` (logged) if absent or unparseable.
pub fn load_routing(source: &McdSource, platform: &str) -> Option<RoutingTable> {
    let rel = [
        format!("Routing/{platform}/routing.{POSTCARD_EXT}"),
        format!("Routing/{platform}/routing.json"),
    ]
    .into_iter()
    .find(|r| source.file_exists(r))?;
    let bytes = source.read(&rel).ok()?;
    decode::<RoutingTable>(&bytes, &rel)
        .inspect_err(|e| tracing::warn!(platform, "ignoring routing table: {e}"))
        .ok()
}

/// The shared `OnceLock` for `key`, created on first use.
fn slot<K: Hash + Eq, V>(map: &Mutex<HashMap<K, Arc<OnceLock<V>>>>, key: K) -> Arc<OnceLock<V>> {
    map.lock().unwrap().entry(key).or_default().clone()
}

// ─── Cache ──────────────────────────────────────────────────────────────────

/// `(platform, bv)` → lazily-resolved addresses. One `OnceLock` per slot, so
/// concurrent connects resolve once without holding the map lock.
type RoutingEntries = HashMap<(String, String), Arc<OnceLock<CanAddresses>>>;

/// `platform` → lazily-loaded `Routing/<platform>/routing.json`, if present.
/// `None` once loaded means the file was absent or unparseable.
type TableEntries = HashMap<String, Arc<OnceLock<Option<RoutingTable>>>>;

/// Process-wide cache of `(platform, bv) → CanAddresses`.
#[derive(Default)]
pub struct RoutingCache {
    entries: Mutex<RoutingEntries>,
    tables: Mutex<TableEntries>,
}

impl RoutingCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Addresses for `(platform, bv)`; a miss is logged and cached as
    /// [`ECM_DEFAULTS`].
    pub fn get(&self, source: &McdSource, platform: &str, bv: &str) -> CanAddresses {
        let slot = slot(&self.entries, (platform.to_string(), bv.to_string()));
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

    /// `bv`'s entry in the platform table, loaded on first use. `None` when
    /// the file is absent or the BV unlisted.
    fn table_lookup(&self, source: &McdSource, platform: &str, bv: &str) -> Option<CanAddresses> {
        let slot = slot(&self.tables, platform.to_string());
        let table = slot.get_or_init(|| load_routing(source, platform));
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
