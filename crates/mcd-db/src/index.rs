//! In-memory index of an MCD_Data_Output data set.
//!
//! The raw dump is large (PIDs alone ~8 GB), so [`McdIndex`] never reads
//! heavy content up front.  It walks the layout once — recording which
//! platforms and Base Variants exist and the relative path of each per-BV
//! data file — and reads file *contents* on demand through its [`McdSource`]
//! via the `load_*` methods on [`BaseVariantIndex`].
//!
//! The source can be a loose directory tree or a packed `MCD_Data_Output.zip`
//! (see [`McdSource`]); the index API is identical either way.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::basic_settings::{self, BasicSettingsFile};
use crate::did_records::{self, DidRecordError};
use crate::dtcs::{self, DtcError};
use crate::freezeframe::{self, FreezeFrameCatalog, FreezeFrameError};
use crate::model::{DidDef, Dtc, EcuVariantPattern, Protocol};
use crate::mwb::{self, Mwb, MwbError};
use crate::output_tests::{self, OutputTestsFile};
use crate::patterns;
use crate::services::{self, ServicesFile};
use crate::source::McdSource;

#[derive(Debug, Clone, Default)]
pub struct McdIndex {
    /// Where file contents are read from — a directory or a ZIP archive.
    pub source: McdSource,
    /// Platforms found under `PIDs/` (`VW37X`, `AU37X`, ...).
    pub platforms: BTreeMap<String, Platform>,
}

#[derive(Debug, Clone, Default)]
pub struct Platform {
    pub name: String,
    /// Base variants discovered in `PIDs/<platform>/`.
    pub base_variants: BTreeMap<String, BaseVariantIndex>,
}

/// Per-Base-Variant layout: relative paths into the [`McdSource`], plus the
/// source itself so the `load_*` methods are self-contained.
#[derive(Debug, Clone)]
pub struct BaseVariantIndex {
    /// `BV_EnginContrModul1UDS` etc.
    pub name: String,
    /// Diagnostic transport. A `Kwp2000Tp20` BV is a routing-only stub paired
    /// to its UDS sibling's data (the `*_dir`/`*_path` fields below point at the
    /// sibling), reached over VW TP2.0 at runtime.
    pub protocol: Protocol,
    /// The data source — cheap to clone (a path or an `Arc`).
    source: McdSource,
    /// `PIDs/<platform>/<bv>/MWB_BV_<bv>.json`, if present.
    pub bv_pids_path: Option<String>,
    /// EV short-name → `PIDs/<platform>/<bv>/MWB_EV_<short>.json`.
    pub ev_pids: BTreeMap<String, String>,
    /// `DTCs/<platform>/<bv>/`, if present.
    pub dtcs_dir: Option<String>,
    /// `Patterns/<platform>/<bv>/`, if present.
    pub patterns_dir: Option<String>,
    /// `Adapts/<platform>/<bv>/`, if present.
    pub adapts_dir: Option<String>,
    /// `Coding/<platform>/<bv>/`, if present.
    pub coding_dir: Option<String>,
    /// `FreezeFrame/<platform>/<bv>/`, if present.
    pub freezeframe_dir: Option<String>,
    /// `BasicSettings/<platform>/<bv>/`, if present.
    pub basic_settings_dir: Option<String>,
    /// `OutputTests/<platform>/<bv>/`, if present.
    pub output_tests_dir: Option<String>,
    /// `Services/<platform>/<bv>/`, if present.
    pub services_dir: Option<String>,
}

impl McdIndex {
    /// Index a loose `MCD_Data_Output/` directory tree.
    pub fn scan(root: impl Into<PathBuf>) -> std::io::Result<Self> {
        Self::open(McdSource::Dir(root.into()))
    }

    /// Index a packed `MCD_Data_Output.zip` archive.
    pub fn open_zip(path: impl Into<PathBuf>) -> std::io::Result<Self> {
        Self::open(McdSource::open_zip(path)?)
    }

    /// Walk a data source once and build the index.  Only directory listings
    /// are touched here — never file contents.
    pub fn open(source: McdSource) -> std::io::Result<Self> {
        let mut platforms: BTreeMap<String, Platform> = BTreeMap::new();

        let (_, platform_dirs) = source.list("PIDs");
        for platform_name in platform_dirs {
            let mut platform = Platform {
                name: platform_name.clone(),
                base_variants: BTreeMap::new(),
            };

            let (_, bv_dirs) = source.list(&format!("PIDs/{platform_name}"));
            for bv_name in bv_dirs {
                let bv_rel = format!("PIDs/{platform_name}/{bv_name}");
                let (files, _) = source.list(&bv_rel);

                let mut bv_pids_path = None;
                let mut ev_pids = BTreeMap::new();
                for name in files {
                    let Some(stem) = data_file_stem(&name) else {
                        continue;
                    };
                    if stem.starts_with("MWB_BV_") {
                        bv_pids_path = Some(format!("{bv_rel}/{name}"));
                    } else if let Some(short) = stem.strip_prefix("MWB_EV_") {
                        ev_pids.insert(format!("EV_{short}"), format!("{bv_rel}/{name}"));
                    }
                }

                platform.base_variants.insert(
                    bv_name.clone(),
                    BaseVariantIndex {
                        name: bv_name.clone(),
                        protocol: Protocol::Uds,
                        source: source.clone(),
                        bv_pids_path,
                        ev_pids,
                        dtcs_dir: section_dir(&source, "DTCs", &platform_name, &bv_name),
                        patterns_dir: section_dir(&source, "Patterns", &platform_name, &bv_name),
                        adapts_dir: section_dir(&source, "Adapts", &platform_name, &bv_name),
                        coding_dir: section_dir(&source, "Coding", &platform_name, &bv_name),
                        freezeframe_dir: section_dir(
                            &source,
                            "FreezeFrame",
                            &platform_name,
                            &bv_name,
                        ),
                        basic_settings_dir: section_dir(
                            &source,
                            "BasicSettings",
                            &platform_name,
                            &bv_name,
                        ),
                        output_tests_dir: section_dir(
                            &source,
                            "OutputTests",
                            &platform_name,
                            &bv_name,
                        ),
                        services_dir: section_dir(&source, "Services", &platform_name, &bv_name),
                    },
                );
            }
            platforms.insert(platform_name, platform);
        }

        // Pair KWP2000-on-TP2.0 base variants (routing-only stubs) with their
        // UDS sibling's data so they're selectable and fully decodable over
        // TP2.0. The KWP BV inherits the sibling's section paths; only its
        // `name`/`protocol` differ. Orphans with no UDS sibling on the platform
        // are skipped — there'd be nothing to decode.
        for platform in platforms.values_mut() {
            let Some(table) = crate::routing::load_routing(&source, &platform.name) else {
                continue;
            };
            let paired: Vec<(String, BaseVariantIndex)> = table
                .addresses
                .iter()
                .filter(|(_, addr)| addr.protocol == Protocol::Kwp2000Tp20)
                .filter_map(|(kwp_name, _)| {
                    let sibling = kwp_name.replace("KWP2000CAN20", "UDS");
                    let uds = platform.base_variants.get(&sibling)?;
                    let mut idx = uds.clone();
                    idx.name = kwp_name.clone();
                    idx.protocol = Protocol::Kwp2000Tp20;
                    Some((kwp_name.clone(), idx))
                })
                .collect();
            platform.base_variants.extend(paired);
        }
        Ok(McdIndex { source, platforms })
    }

    pub fn platform(&self, name: &str) -> Option<&Platform> {
        self.platforms.get(name)
    }

    pub fn base_variant(&self, platform: &str, bv: &str) -> Option<&BaseVariantIndex> {
        self.platforms.get(platform)?.base_variants.get(bv)
    }
}

impl BaseVariantIndex {
    /// Load the Base-Variant measured-value table (`MWB_BV_*.json`).
    /// `None` when this BV has no BV PIDs file indexed.
    pub fn load_bv_pids(&self) -> Option<Result<Mwb, MwbError>> {
        let rel = self.bv_pids_path.clone()?;
        Some(self.read_mwb(&rel))
    }

    /// Load an EV measured-value table by short name (e.g.
    /// `"EV_ECM00CSI01105E907309A_001"`).  Revision-tolerant: an EV reporting
    /// `_001` still finds `MWB_EV_X_003.json` if that's all that's on disk.
    pub fn load_ev_pids(&self, short_name: &str) -> Option<Result<Mwb, MwbError>> {
        let rel = self.ev_pids_rel(short_name)?.to_string();
        Some(self.read_mwb(&rel))
    }

    fn ev_pids_rel(&self, short_name: &str) -> Option<&str> {
        if let Some(p) = self.ev_pids.get(short_name) {
            return Some(p);
        }
        let target = strip_revision(short_name);
        self.ev_pids
            .iter()
            .find(|(k, _)| strip_revision(k) == target)
            .map(|(_, v)| v.as_str())
    }

    fn read_mwb(&self, rel: &str) -> Result<Mwb, MwbError> {
        let bytes = self.source.read(rel).map_err(|source| MwbError::Io {
            path: rel.to_string(),
            source,
        })?;
        mwb::parse_mwb(&bytes, rel)
    }

    /// All `PAT_*` ECU-variant patterns for this BV.  Parse errors on
    /// individual files are logged and skipped (mirrors `load_patterns_for_bv`).
    pub fn load_patterns(&self) -> Vec<EcuVariantPattern> {
        let Some(dir) = self.patterns_dir.as_deref() else {
            return Vec::new();
        };
        let (files, _) = self.source.list(dir);
        let mut out = Vec::new();
        for name in files {
            if !name.starts_with("PAT_") || data_file_stem(&name).is_none() {
                continue;
            }
            let rel = format!("{dir}/{name}");
            match self.source.read(&rel) {
                Ok(bytes) => match patterns::parse_pattern(&bytes, &rel) {
                    Ok(p) => out.push(p),
                    Err(e) => tracing::warn!("pattern parse error in {rel}: {e}"),
                },
                Err(e) => tracing::warn!("pattern read error {rel}: {e}"),
            }
        }
        out
    }

    /// Load this EV's DTC description table (`DTCDOP_VAGUDS_<short>`).
    /// `None` when no matching file is indexed.
    pub fn load_ev_dtcs(&self, short_name: &str) -> Option<Result<Vec<Dtc>, DtcError>> {
        let rel = find_ev_file(
            &self.source,
            self.dtcs_dir.as_deref(),
            "DTCDOP_VAGUDS_",
            short_name,
        )?;
        let r = self
            .source
            .read(&rel)
            .map_err(|source| DtcError::Io {
                path: rel.clone(),
                source,
            })
            .and_then(|b| dtcs::parse_dtc_text(&b, &rel));
        Some(r)
    }

    /// Load this EV's adaptation records (`ADP_<short>`).
    pub fn load_ev_adapts(&self, short_name: &str) -> Option<Result<Vec<DidDef>, DidRecordError>> {
        let rel = find_ev_file(&self.source, self.adapts_dir.as_deref(), "ADP_", short_name)?;
        Some(self.read_did_records(&rel))
    }

    /// Load this EV's coding records (`VRC_<short>`).
    pub fn load_ev_coding(&self, short_name: &str) -> Option<Result<Vec<DidDef>, DidRecordError>> {
        let rel = find_ev_file(&self.source, self.coding_dir.as_deref(), "VRC_", short_name)?;
        Some(self.read_did_records(&rel))
    }

    fn read_did_records(&self, rel: &str) -> Result<Vec<DidDef>, DidRecordError> {
        let bytes = self.source.read(rel).map_err(|source| DidRecordError::Io {
            path: rel.to_string(),
            source,
        })?;
        did_records::parse_did_records(&bytes, rel)
    }

    /// Load this EV's freeze-frame schema catalog (`FF_<short>`).
    ///
    /// `None` when this ECU variant has no `FF_EV_*` file of its own — which
    /// is the common case, not the exception: `mcd-extract` only emits one
    /// when the *variant's own* layer declares `MUX_DTCExtenDataRecor`, and
    /// most variants inherit it from the base variant instead (the engine ECU
    /// on VW37X has 858 variants and 37 `FF_EV_*` files).  Use
    /// [`load_freezeframe`](Self::load_freezeframe) to pick up the base
    /// variant's catalog in that case.
    pub fn load_ev_freezeframe(
        &self,
        short_name: &str,
    ) -> Option<Result<FreezeFrameCatalog, FreezeFrameError>> {
        let rel = find_ev_file(
            &self.source,
            self.freezeframe_dir.as_deref(),
            "FF_",
            short_name,
        )?;
        Some(self.read_freezeframe(&rel))
    }

    /// Load the Base-Variant freeze-frame schema catalog (`FF_BV_*`).
    ///
    /// This is the inherited definition every ECU variant of the BV falls back
    /// to, and it is a superset: on VW37X `BV_EnginContrModul1UDS` it carries
    /// records `0x01`/`0x02`/`0x70`/`0x71` *and* the OBD ones (`0x91`–`0x93`)
    /// that the per-EV files omit.
    pub fn load_bv_freezeframe(&self) -> Option<Result<FreezeFrameCatalog, FreezeFrameError>> {
        // Found by scanning for the `FF_BV_*` stem rather than by building
        // `FF_<self.name>`: a KWP2000/TP2.0 stub BV carries its UDS sibling's
        // section directories under its own name, so the two would not match.
        let dir = self.freezeframe_dir.as_deref()?;
        let (files, _) = self.source.list(dir);
        let name = files
            .into_iter()
            .find(|n| data_file_stem(n).is_some_and(|s| s.starts_with("FF_BV_")))?;
        Some(self.read_freezeframe(&format!("{dir}/{name}")))
    }

    /// The freeze-frame catalog to decode `0x19 0x06` responses with: this ECU
    /// variant's own, else the base variant's inherited one.  `None` only when
    /// the BV has no freeze-frame data at all.
    pub fn load_freezeframe(
        &self,
        short_name: Option<&str>,
    ) -> Option<Result<FreezeFrameCatalog, FreezeFrameError>> {
        short_name
            .and_then(|ev| self.load_ev_freezeframe(ev))
            .or_else(|| self.load_bv_freezeframe())
    }

    fn read_freezeframe(&self, rel: &str) -> Result<FreezeFrameCatalog, FreezeFrameError> {
        let bytes = self
            .source
            .read(rel)
            .map_err(|source| FreezeFrameError::Io {
                path: rel.to_string(),
                source,
            })?;
        freezeframe::parse_freezeframe(&bytes, rel).map_err(|source| FreezeFrameError::Parse {
            path: rel.to_string(),
            source,
        })
    }

    /// Load this EV's Basic Settings catalog (`BS_<short>`).
    pub fn load_ev_basic_settings(
        &self,
        short_name: &str,
    ) -> Option<Result<BasicSettingsFile, basic_settings::LoadError>> {
        let rel = find_ev_file(
            &self.source,
            self.basic_settings_dir.as_deref(),
            "BS_",
            short_name,
        )?;
        let r = self
            .source
            .read(&rel)
            .map_err(|source| basic_settings::LoadError::Io {
                path: rel.clone(),
                source,
            })
            .and_then(|b| basic_settings::parse_basic_settings(&b, &rel));
        Some(r)
    }

    /// Load this EV's Output Tests catalog (`OT_<short>`).
    pub fn load_ev_output_tests(
        &self,
        short_name: &str,
    ) -> Option<Result<OutputTestsFile, output_tests::LoadError>> {
        let rel = find_ev_file(
            &self.source,
            self.output_tests_dir.as_deref(),
            "OT_",
            short_name,
        )?;
        let r = self
            .source
            .read(&rel)
            .map_err(|source| output_tests::LoadError::Io {
                path: rel.clone(),
                source,
            })
            .and_then(|b| output_tests::parse_output_tests(&b, &rel));
        Some(r)
    }

    /// Load this base variant's diagnostic-service catalog (`SVC_<bv>`).
    ///
    /// Found by scanning for the `SVC_` stem: a KWP2000/TP2.0 stub BV carries
    /// its UDS sibling's section directories under its own name.
    pub fn load_services(&self) -> Option<Result<ServicesFile, services::LoadError>> {
        let dir = self.services_dir.as_deref()?;
        let (files, _) = self.source.list(dir);
        let name = files
            .into_iter()
            .find(|n| data_file_stem(n).is_some_and(|s| s.starts_with("SVC_")))?;
        let rel = format!("{dir}/{name}");
        let r = self
            .source
            .read(&rel)
            .map_err(|source| services::LoadError::Io {
                path: rel.clone(),
                source,
            })
            .and_then(|b| services::parse_services(&b, &rel));
        Some(r)
    }
}

/// `<section>/<platform>/<bv>` when that directory exists in `source`.
fn section_dir(source: &McdSource, section: &str, platform: &str, bv: &str) -> Option<String> {
    let rel = format!("{section}/{platform}/{bv}");
    source.dir_exists(&rel).then_some(rel)
}

/// Strip a recognised section-file extension (`.json` or `.postcard`),
/// yielding the bare stem; `None` for any other file.
fn data_file_stem(name: &str) -> Option<&str> {
    name.strip_suffix(".json")
        .or_else(|| name.strip_suffix(".postcard"))
}

/// Locate `<dir>/<prefix><short_name>.<ext>` in `source`, where `<ext>` is
/// `postcard` or `json`, falling back to a revision-tolerant prefix match
/// that strips a trailing `_NNN` suffix.  The packed binary file wins over
/// JSON when both are present.
fn find_ev_file(
    source: &McdSource,
    dir: Option<&str>,
    prefix: &str,
    short_name: &str,
) -> Option<String> {
    let dir = dir?;
    for ext in ["postcard", "json"] {
        let exact = format!("{dir}/{prefix}{short_name}.{ext}");
        if source.file_exists(&exact) {
            return Some(exact);
        }
    }
    let target = strip_revision(short_name);
    let (files, _) = source.list(dir);
    for name in files {
        let Some(stem) = data_file_stem(&name) else {
            continue;
        };
        if let Some(rest) = stem.strip_prefix(prefix) {
            if strip_revision(rest) == target {
                return Some(format!("{dir}/{name}"));
            }
        }
    }
    None
}

/// Drop a trailing `_NNN` revision suffix.
fn strip_revision(short: &str) -> &str {
    if let Some(pos) = short.rfind('_') {
        let suffix = &short[pos + 1..];
        if suffix.len() >= 2 && suffix.chars().all(|c| c.is_ascii_digit()) {
            return &short[..pos];
        }
    }
    short
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CanAddresses, RoutingTable, Tp20Addressing};
    use std::collections::BTreeMap;

    /// One `FF_*` record wrapping a single 8-bit parameter, named `name`.
    fn ff_record(name: &str, id: u32) -> serde_json::Value {
        serde_json::json!({
            "name": name,
            "description": null,
            "lower_limit": id, "upper_limit": id, "data_offset": 1,
            "obj": {
                "type": "STRUCTURE", "long_name": name, "description": null,
                "byte_size": 1,
                "parameters": [{
                    "type": "PARAMETER", "long_name": "x",
                    "byte_position": 0, "bit_position": 0,
                    "parameter_type": "VALUE", "default_value": null,
                    "dop": { "type": "DOP", "coded_base_data_type": "A_UINT32",
                             "bit_length": 8, "endianness": "big",
                             "compu_category": "IDENTICAL" }
                }]
            }
        })
    }

    /// Most ECU variants have no `FF_EV_*` of their own — `mcd-extract` only
    /// writes one when the variant's *own* layer declares the extended-data
    /// MUX — so the base variant's catalog has to stand in, or `0x19 0x06`
    /// responses decode to nothing.
    #[test]
    fn freezeframe_falls_back_to_the_base_variant_catalog() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("PIDs/PLAT/BV_Foo")).unwrap();
        let ff = root.join("FreezeFrame/PLAT/BV_Foo");
        std::fs::create_dir_all(&ff).unwrap();
        let write = |name: &str, recs: serde_json::Value| {
            std::fs::write(ff.join(name), serde_json::to_vec(&recs).unwrap()).unwrap()
        };
        write(
            "FF_BV_Foo.json",
            serde_json::json!([ff_record("inherited", 1)]),
        );
        write(
            "FF_EV_HasOwn_001.json",
            serde_json::json!([ff_record("own", 1)]),
        );

        let index = McdIndex::scan(root).unwrap();
        let bv = index
            .platform("PLAT")
            .unwrap()
            .base_variants
            .get("BV_Foo")
            .unwrap();

        let name_of = |ev: Option<&str>| {
            bv.load_freezeframe(ev)
                .unwrap()
                .unwrap()
                .lookup(1)
                .unwrap()
                .name
                .clone()
        };
        // A variant with its own file keeps it...
        assert_eq!(name_of(Some("EV_HasOwn_001")), "own");
        // ...one without falls back, as does an undetected variant.
        assert_eq!(name_of(Some("EV_Inherits_001")), "inherited");
        assert_eq!(name_of(None), "inherited");
        // The per-EV loader still reports "no file of its own".
        assert!(bv.load_ev_freezeframe("EV_Inherits_001").is_none());
    }

    #[test]
    fn kwp_bv_pairs_to_uds_sibling_and_orphans_are_hidden() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        // A UDS sibling with a PIDs dir, so it is indexed with a data path.
        let pids = root.join("PIDs/PLAT/BV_FooUDS");
        std::fs::create_dir_all(&pids).unwrap();
        std::fs::write(pids.join("MWB_BV_Foo.json"), "[]").unwrap();

        // Routing: the UDS BV, a KWP BV with a sibling, and an orphan KWP BV.
        let tp20 = |dest| CanAddresses {
            tx: 0x200,
            rx: 0x200 + u32::from(dest),
            protocol: Protocol::Kwp2000Tp20,
            tp20: Some(Tp20Addressing {
                dest,
                setup_id: 0x200,
                ecu_tx_id: 0x300,
            }),
            doip: None,
            func_tx: None,
        };
        let mut addresses = BTreeMap::new();
        addresses.insert(
            "BV_FooUDS".to_string(),
            CanAddresses {
                tx: 0x7E0,
                rx: 0x7E8,
                ..Default::default()
            },
        );
        addresses.insert("BV_FooKWP2000CAN20".to_string(), tp20(1));
        addresses.insert("BV_OrphanKWP2000CAN20".to_string(), tp20(2));
        let table = RoutingTable {
            platform: "PLAT".into(),
            addresses,
            ..Default::default()
        };
        let rdir = root.join("Routing/PLAT");
        std::fs::create_dir_all(&rdir).unwrap();
        std::fs::write(
            rdir.join("routing.json"),
            serde_json::to_vec(&table).unwrap(),
        )
        .unwrap();

        let index = McdIndex::scan(root).unwrap();
        let plat = index.platform("PLAT").unwrap();

        let uds = plat.base_variants.get("BV_FooUDS").unwrap();
        assert_eq!(uds.protocol, Protocol::Uds);

        // The KWP BV is selectable, tagged TP2.0, and inherits the sibling data.
        let kwp = plat.base_variants.get("BV_FooKWP2000CAN20").unwrap();
        assert_eq!(kwp.protocol, Protocol::Kwp2000Tp20);
        assert_eq!(kwp.bv_pids_path, uds.bv_pids_path);

        // The orphan (no UDS sibling) is hidden.
        assert!(!plat.base_variants.contains_key("BV_OrphanKWP2000CAN20"));
    }
}
