//! In-memory index of an MCD_Data_Output data set.
//!
//! [`McdIndex`] walks the layout once (platforms, base variants, per-BV file
//! paths) and reads contents on demand through the `load_*` methods on
//! [`BaseVariantIndex`]. The [`McdSource`] may be a directory or a ZIP; the
//! API is identical either way.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::decode::{self, SectionError};
use crate::freezeframe::FreezeFrameCatalog;
use crate::model::{
    BasicSettingsFile, DidDef, Dtc, EcuVariantPattern, OutputTestsFile, Protocol, ServicesFile,
};
use crate::mwb::Mwb;
use crate::source::McdSource;

/// A per-base-variant data section: the top-level directory it lives in and
/// the file-name prefix of its per-ECU-variant files. Adding a section is one
/// row here plus a `load_ev_*` wrapper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Dtcs,
    Patterns,
    Adapts,
    Coding,
    FreezeFrame,
    BasicSettings,
    OutputTests,
    Services,
}

impl Section {
    pub const ALL: [Section; 8] = [
        Section::Dtcs,
        Section::Patterns,
        Section::Adapts,
        Section::Coding,
        Section::FreezeFrame,
        Section::BasicSettings,
        Section::OutputTests,
        Section::Services,
    ];

    /// Top-level directory.
    pub const fn dir(self) -> &'static str {
        match self {
            Section::Dtcs => "DTCs",
            Section::Patterns => "Patterns",
            Section::Adapts => "Adapts",
            Section::Coding => "Coding",
            Section::FreezeFrame => "FreezeFrame",
            Section::BasicSettings => "BasicSettings",
            Section::OutputTests => "OutputTests",
            Section::Services => "Services",
        }
    }

    /// File-name prefix of the per-ECU-variant files.
    pub const fn prefix(self) -> &'static str {
        match self {
            Section::Dtcs => "DTCDOP_VAGUDS_",
            Section::Patterns => "PAT_",
            Section::Adapts => "ADP_",
            Section::Coding => "VRC_",
            Section::FreezeFrame => "FF_",
            Section::BasicSettings => "BS_",
            Section::OutputTests => "OT_",
            Section::Services => "SVC_",
        }
    }
}

/// Every top-level directory of a data set: `PIDs`, `Routing`, and one per
/// [`Section`]. The one list `pack-data` and the ZIP reader both use.
pub const SECTION_DIRS: [&str; Section::ALL.len() + 2] = {
    let mut dirs = ["PIDs", "Routing", "", "", "", "", "", "", "", ""];
    let mut i = 0;
    while i < Section::ALL.len() {
        dirs[i + 2] = Section::ALL[i].dir();
        i += 1;
    }
    dirs
};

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
    /// `<section>/<platform>/<bv>` for each section this BV publishes.
    dirs: BTreeMap<Section, String>,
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
                let bv = BaseVariantIndex::index(&source, &platform_name, bv_name);
                platform.base_variants.insert(bv.name.clone(), bv);
            }
            platforms.insert(platform_name, platform);
        }

        // A KWP2000/TP2.0 BV is a routing-only stub: it takes its UDS
        // sibling's section paths, differing only in name and protocol.
        // Orphans with no UDS sibling are hidden.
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
    /// Locate one BV's files: its `MWB_*` tables and each section directory
    /// it publishes. Directory listings only — never file contents.
    fn index(source: &McdSource, platform: &str, name: String) -> Self {
        let bv_rel = format!("PIDs/{platform}/{name}");
        let (files, _) = source.list(&bv_rel);
        let mut bv_pids_path = None;
        let mut ev_pids = BTreeMap::new();
        // `files` is sorted, so `.postcard` (last) wins over `.json` when
        // both exist.
        for file in files {
            let Some(stem) = data_file_stem(&file) else {
                continue;
            };
            if stem.starts_with("MWB_BV_") {
                bv_pids_path = Some(format!("{bv_rel}/{file}"));
            } else if let Some(short) = stem.strip_prefix("MWB_EV_") {
                ev_pids.insert(format!("EV_{short}"), format!("{bv_rel}/{file}"));
            }
        }
        let dirs = Section::ALL
            .iter()
            .filter_map(|&sec| {
                let rel = format!("{}/{platform}/{name}", sec.dir());
                source.dir_exists(&rel).then_some((sec, rel))
            })
            .collect();
        BaseVariantIndex {
            name,
            protocol: Protocol::Uds,
            source: source.clone(),
            bv_pids_path,
            ev_pids,
            dirs,
        }
    }

    /// The directory this BV publishes `section` under, if any.
    pub fn section_dir(&self, section: Section) -> Option<&str> {
        self.dirs.get(&section).map(String::as_str)
    }

    /// Read and decode this BV's file for `section` matching ECU variant `ev`.
    /// `None` when the section, or the variant's file in it, is absent.
    fn load_ev<T: serde::de::DeserializeOwned>(
        &self,
        section: Section,
        ev: &str,
    ) -> Option<Result<T, SectionError>> {
        let rel = find_ev_file(
            &self.source,
            self.section_dir(section),
            section.prefix(),
            ev,
        )?;
        Some(self.read(&rel))
    }

    /// Read and decode the one file in `section` whose stem starts with
    /// `stem`. Found by scanning rather than by building `<stem><self.name>`:
    /// a KWP/TP2.0 stub BV carries its UDS sibling's sections under its own
    /// name, so the two would not match.
    fn load_bv<T: serde::de::DeserializeOwned>(
        &self,
        section: Section,
        stem: &str,
    ) -> Option<Result<T, SectionError>> {
        let dir = self.section_dir(section)?;
        let (files, _) = self.source.list(dir);
        let name = files
            .into_iter()
            .find(|n| data_file_stem(n).is_some_and(|s| s.starts_with(stem)))?;
        Some(self.read(&format!("{dir}/{name}")))
    }

    fn read<T: serde::de::DeserializeOwned>(&self, rel: &str) -> Result<T, SectionError> {
        let bytes = self.source.read(rel).map_err(|source| SectionError::Io {
            path: rel.to_string(),
            source,
        })?;
        decode::parse(&bytes, rel)
    }

    /// Load the Base-Variant measured-value table (`MWB_BV_*`).
    pub fn load_bv_pids(&self) -> Option<Result<Mwb, SectionError>> {
        Some(self.read(self.bv_pids_path.as_deref()?))
    }

    /// Load an EV measured-value table by short name (e.g.
    /// `"EV_ECM00CSI01105E907309A_001"`).  Revision-tolerant: an EV reporting
    /// `_001` still finds `MWB_EV_X_003` if that is all that is on disk.
    pub fn load_ev_pids(&self, short_name: &str) -> Option<Result<Mwb, SectionError>> {
        let key = find_revision_tolerant(self.ev_pids.keys().map(String::as_str), short_name)?;
        Some(self.read(&self.ev_pids[key]))
    }

    /// All `PAT_*` ECU-variant patterns for this BV. A file that fails to
    /// load is logged and skipped — one bad pattern must not hide the rest.
    pub fn load_patterns(&self) -> Vec<EcuVariantPattern> {
        let Some(dir) = self.section_dir(Section::Patterns) else {
            return Vec::new();
        };
        let (files, _) = self.source.list(dir);
        files
            .into_iter()
            .filter(|n| n.starts_with(Section::Patterns.prefix()) && data_file_stem(n).is_some())
            .filter_map(|name| match self.read(&format!("{dir}/{name}")) {
                Ok(p) => Some(p),
                Err(e) => {
                    tracing::warn!("pattern load error: {e}");
                    None
                }
            })
            .collect()
    }

    /// This EV's DTC description table (`DTCDOP_VAGUDS_<short>`).
    pub fn load_ev_dtcs(&self, ev: &str) -> Option<Result<Vec<Dtc>, SectionError>> {
        self.load_ev(Section::Dtcs, ev)
    }

    /// This EV's adaptation records (`ADP_<short>`).
    pub fn load_ev_adapts(&self, ev: &str) -> Option<Result<Vec<DidDef>, SectionError>> {
        self.load_ev(Section::Adapts, ev)
    }

    /// This EV's coding records (`VRC_<short>`).
    pub fn load_ev_coding(&self, ev: &str) -> Option<Result<Vec<DidDef>, SectionError>> {
        self.load_ev(Section::Coding, ev)
    }

    /// This EV's Basic Settings catalog (`BS_<short>`).
    pub fn load_ev_basic_settings(
        &self,
        ev: &str,
    ) -> Option<Result<BasicSettingsFile, SectionError>> {
        self.load_ev(Section::BasicSettings, ev)
    }

    /// This EV's Output Tests catalog (`OT_<short>`).
    pub fn load_ev_output_tests(&self, ev: &str) -> Option<Result<OutputTestsFile, SectionError>> {
        self.load_ev(Section::OutputTests, ev)
    }

    /// This base variant's diagnostic-service catalog (`SVC_<bv>`).
    pub fn load_services(&self) -> Option<Result<ServicesFile, SectionError>> {
        self.load_bv(Section::Services, Section::Services.prefix())
    }

    /// This variant's own `FF_EV_*`. Usually `None`: `mcd-extract` writes one
    /// only when the variant's own layer declares the MUX. Prefer
    /// [`load_freezeframe`](Self::load_freezeframe).
    pub fn load_ev_freezeframe(
        &self,
        ev: &str,
    ) -> Option<Result<FreezeFrameCatalog, SectionError>> {
        self.load_ev(Section::FreezeFrame, ev)
    }

    /// The base variant's `FF_BV_*` — a superset of every per-EV file.
    pub fn load_bv_freezeframe(&self) -> Option<Result<FreezeFrameCatalog, SectionError>> {
        self.load_bv(Section::FreezeFrame, "FF_BV_")
    }

    /// The catalog to decode `0x19 0x06` responses with: this ECU variant's
    /// own, else the base variant's inherited one. `None` only when the BV
    /// has no freeze-frame data at all.
    pub fn load_freezeframe(
        &self,
        short_name: Option<&str>,
    ) -> Option<Result<FreezeFrameCatalog, SectionError>> {
        short_name
            .and_then(|ev| self.load_ev_freezeframe(ev))
            .or_else(|| self.load_bv_freezeframe())
    }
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
    let (files, _) = source.list(dir);
    let stems = files
        .iter()
        .filter_map(|n| data_file_stem(n)?.strip_prefix(prefix));
    let stem = find_revision_tolerant(stems, short_name)?;
    files
        .iter()
        .find(|n| data_file_stem(n).is_some_and(|s| s.ends_with(stem)))
        .map(|name| format!("{dir}/{name}"))
}

/// The name equal to `wanted`, else the first equal to it with the trailing
/// `_NNN` revision stripped from both.
pub fn find_revision_tolerant<'a>(
    names: impl Iterator<Item = &'a str> + Clone,
    wanted: &str,
) -> Option<&'a str> {
    let target = strip_revision(wanted);
    names
        .clone()
        .find(|n| *n == wanted)
        .or_else(|| names.clone().find(|n| strip_revision(n) == target))
}

/// Drop a trailing `_NNN` revision suffix.
pub fn strip_revision(short: &str) -> &str {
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
