//! End-to-end check of the postcard runtime path.
//!
//! A small MCD tree written as `.postcard` section files — exactly what
//! `pack-data` produces — must index and load identically to JSON, and a
//! tree that mixes the two extensions in one platform must work too.

use std::fs;
use std::path::Path;

use mcd_db::model::*;
use mcd_db::routing::RoutingCache;
use mcd_db::{McdIndex, McdSource};

/// Transcode a JSON fixture to postcard bytes, the way `pack-data` does.
fn to_postcard<T>(json: &str) -> Vec<u8>
where
    T: serde::de::DeserializeOwned + serde::Serialize,
{
    let value: T = serde_json::from_str(json).expect("fixture JSON parses");
    postcard::to_stdvec(&value).expect("postcard encodes")
}

fn write(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// One BV DID and one EV DID; the EV DID carries a TEXTTABLE leaf with
/// `JsonValue` compu-scale limits and a `default_value` wrapper, so the
/// format-aware schema spots are exercised through the real loader.
const BV_PIDS_JSON: &str = r#"[
  { "did": 4097, "long_name": "BV Measured Value",
    "structure": { "long_name": "S", "byte_size": 1,
      "parameters": [
        { "long_name": "p", "byte_position": 0, "parameter_type": "VALUE",
          "dop": { "type": "DOP", "coded_base_data_type": "A_UINT32",
                   "bit_length": 8, "compu_category": "IDENTICAL" } } ] } }
]"#;

const EV_PIDS_JSON: &str = r#"[
  { "did": 8194, "long_name": "EV Measured Value",
    "structure": { "long_name": "S", "byte_size": 1,
      "parameters": [
        { "long_name": "switch", "byte_position": 0, "parameter_type": "VALUE",
          "default_value": { "data_type": "A_UINT32", "value": 1 },
          "dop": { "type": "DOP", "coded_base_data_type": "A_UINT32",
                   "bit_length": 8, "compu_category": "TEXTTABLE",
                   "compu_scales": [
                     { "lower_limit": 0, "upper_limit": 0, "long_name": "OFF" },
                     { "lower_limit": 1, "upper_limit": 1, "long_name": "ON" } ] } } ] } }
]"#;

const DTCS_JSON: &str = r#"[
  { "trouble_code": 2669, "dtc": "P012300", "level": 2,
    "raw_description": "Throttle high" }
]"#;

const PATTERN_JSON: &str = r#"{
  "name": "Foo ECU", "short_name": "EV_Foo_001",
  "matching_patterns": [ { "odx_file_identifier": "ABC123", "odx_file_version": "001" } ]
}"#;

const ROUTING_JSON: &str = r#"{
  "platform": "VW37X",
  "addresses": { "BV_X": { "tx": "0x713", "rx": "0x77D", "func_tx": "0x700" } }
}"#;

/// `request_bytes` is a hex string in JSON and raw bytes in postcard.
const SERVICES_JSON: &str = r#"{
  "bv_short_name": "BV_X",
  "services": [
    { "short_name": "DiagnServi_ClearDiagnInfor", "long_name": "Clear Diagnostic Information",
      "semantic": "FAULTCLEAR", "addressing": "Physical",
      "source_layer": "0.0.0@PR_UDSOnCAN.pr", "request": null,
      "request_bytes": "14FFFFFF" },
    { "short_name": "DiagnServi_ClearResetEmissRelatDiagnInfor",
      "semantic": "FAULTCLEAR", "addressing": "Functional",
      "source_layer": "0.0.0@FG_AllUDSSyste.fg", "request": null,
      "request_bytes": "04" }
  ]
}"#;

/// A full postcard tree indexes and loads, and every format-aware schema spot
/// survives the JSON → postcard → load round-trip.
#[test]
fn postcard_tree_indexes_and_loads() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    write(
        root,
        "PIDs/VW37X/BV_X/MWB_BV_BV_X.postcard",
        &to_postcard::<Vec<DidDef>>(BV_PIDS_JSON),
    );
    write(
        root,
        "PIDs/VW37X/BV_X/MWB_EV_Foo_001.postcard",
        &to_postcard::<Vec<DidDef>>(EV_PIDS_JSON),
    );
    write(
        root,
        "DTCs/VW37X/BV_X/DTCDOP_VAGUDS_EV_Foo_001.postcard",
        &to_postcard::<Vec<Dtc>>(DTCS_JSON),
    );
    write(
        root,
        "Patterns/VW37X/BV_X/PAT_EV_Foo_001.postcard",
        &to_postcard::<EcuVariantPattern>(PATTERN_JSON),
    );
    write(
        root,
        "Routing/VW37X/routing.postcard",
        &to_postcard::<RoutingTable>(ROUTING_JSON),
    );
    write(
        root,
        "Services/VW37X/BV_X/SVC_BV_X.postcard",
        &to_postcard::<ServicesFile>(SERVICES_JSON),
    );

    let idx = McdIndex::scan(root).unwrap();
    let bv = idx
        .base_variant("VW37X", "BV_X")
        .expect("BV indexed from .postcard tree");

    // BV PIDs.
    let bv_pids = bv
        .load_bv_pids()
        .expect("BV PIDs indexed")
        .expect("BV PIDs decode");
    assert!(bv_pids.dids.contains_key(&0x1001));

    // EV PIDs — revision-tolerant lookup, plus the format-aware spots.
    let ev_pids = bv
        .load_ev_pids("EV_Foo_001")
        .expect("EV PIDs indexed")
        .expect("EV PIDs decode");
    let ev_did = &ev_pids.dids[&0x2002];
    let param = &ev_did.structure.parameters[0];
    // `default_value` (a `JsonValue` wrapping an object) round-tripped.
    assert_eq!(param.default_scalar().and_then(|v| v.as_u64()), Some(1));
    // The DOP enum (internally tagged in JSON, externally tagged in postcard).
    let Some(Dop::Leaf(leaf)) = &param.dop else {
        panic!("expected a leaf DOP, got {:?}", param.dop);
    };
    // `JsonValue` compu-scale limits round-tripped.
    assert_eq!(leaf.compu_scales.len(), 2);
    assert_eq!(leaf.compu_scales[1].lower_limit.as_u64(), Some(1));
    assert_eq!(leaf.compu_scales[1].long_name.as_deref(), Some("ON"));

    // DTCs.
    let dtcs = bv
        .load_ev_dtcs("EV_Foo_001")
        .expect("DTCs indexed")
        .expect("DTCs decode");
    assert_eq!(dtcs.len(), 1);
    assert_eq!(dtcs[0].dtc, "P012300");

    // Patterns.
    let patterns = bv.load_patterns();
    assert_eq!(patterns.len(), 1);
    assert_eq!(patterns[0].short_name, "EV_Foo_001");

    // Routing — `CanAddresses` hex-vs-native round-trip.
    let addr = RoutingCache::new().get(&idx.source, "VW37X", "BV_X");
    assert_eq!(
        addr,
        CanAddresses {
            tx: 0x713,
            rx: 0x77D,
            func_tx: Some(0x700),
            ..Default::default()
        }
    );

    // Services — `request_bytes` hex-vs-native round-trip, order preserved.
    let services = bv
        .load_services()
        .expect("services indexed")
        .expect("services decode");
    let clears = mcd_db::services::clear_requests(&services);
    assert_eq!(clears.len(), 2);
    assert_eq!(clears[0].request, vec![0x14, 0xFF, 0xFF, 0xFF]);
    assert_eq!(clears[0].addressing, Addressing::Physical);
    assert_eq!(clears[0].label, "Clear Diagnostic Information");
    assert!(clears[1].is_functional());
    // No `long_name` on the second, so the label falls back to the short name.
    assert_eq!(clears[1].label, "DiagnServi_ClearResetEmissRelatDiagnInfor");
}

/// A platform whose Base Variants mix `.json` and `.postcard` files loads
/// both — the loaders dispatch per file by extension.
#[test]
fn mixed_json_and_postcard_tree() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    // BV_Json keeps raw `mcd-extract` JSON; BV_Pc is packed.
    write(
        root,
        "PIDs/VW37X/BV_Json/MWB_BV_BV_Json.json",
        BV_PIDS_JSON.as_bytes(),
    );
    write(
        root,
        "PIDs/VW37X/BV_Pc/MWB_BV_BV_Pc.postcard",
        &to_postcard::<Vec<DidDef>>(BV_PIDS_JSON),
    );

    let idx = McdIndex::scan(root).unwrap();

    let json_bv = idx.base_variant("VW37X", "BV_Json").unwrap();
    assert!(json_bv
        .load_bv_pids()
        .unwrap()
        .unwrap()
        .dids
        .contains_key(&0x1001));

    let pc_bv = idx.base_variant("VW37X", "BV_Pc").unwrap();
    assert!(pc_bv
        .load_bv_pids()
        .unwrap()
        .unwrap()
        .dids
        .contains_key(&0x1001));
}

/// A loose `.postcard` directory opened as an `McdSource` reads back.
#[test]
fn postcard_dir_source_reads() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        "Routing/VW37X/routing.postcard",
        &to_postcard::<RoutingTable>(ROUTING_JSON),
    );

    let src = McdSource::dir(root);
    assert!(src.file_exists("Routing/VW37X/routing.postcard"));
    let addr = RoutingCache::new().get(&src, "VW37X", "BV_X");
    assert_eq!(
        addr,
        CanAddresses {
            tx: 0x713,
            rx: 0x77D,
            func_tx: Some(0x700),
            ..Default::default()
        }
    );
}

/// Walk up from the working directory looking for a built artifact.
fn find_up(rel: &[&str]) -> Option<std::path::PathBuf> {
    let mut here = std::env::current_dir().ok()?;
    for _ in 0..8 {
        let mut candidate = here.clone();
        for part in rel {
            candidate.push(part);
        }
        if candidate.exists() {
            return Some(candidate);
        }
        if !here.pop() {
            break;
        }
    }
    None
}

/// When the shippable runtime ZIP has been built (`dist/MCD_Data_Output.zip`,
/// produced by `just package-data`), open it the way the GUI does and load
/// every section it carries, asserting the packed data decodes without error.
/// Skipped — so CI still passes — when the ZIP is absent.
///
/// Slow (it decodes thousands of entries from a multi-hundred-MB archive), so
/// it is opt-in: `cargo test -p mcd-db --test postcard_roundtrip -- --ignored`.
#[test]
#[ignore = "slow: decodes the full packed runtime ZIP"]
fn packed_runtime_zip_loads() {
    let Some(zip) = find_up(&["dist", "MCD_Data_Output.zip"]) else {
        eprintln!("skip: dist/MCD_Data_Output.zip not built");
        return;
    };
    let idx = McdIndex::open_zip(&zip).expect("open runtime ZIP");
    assert!(idx.source.is_zip());
    assert!(!idx.platforms.is_empty(), "no platforms in runtime ZIP");

    let mut loaded = 0usize;
    macro_rules! must_load {
        ($label:expr, $opt:expr) => {
            if let Some(result) = $opt {
                result.unwrap_or_else(|e| panic!("{}: {e}", $label));
                loaded += 1;
            }
        };
    }
    for platform in idx.platforms.values() {
        let p = &platform.name;
        for bv in platform.base_variants.values() {
            let b = &bv.name;
            must_load!(format!("{p}/{b} BV-PIDs"), bv.load_bv_pids());
            must_load!(format!("{p}/{b} BV-FreezeFrame"), bv.load_bv_freezeframe());
            for ev in bv.ev_pids.keys() {
                must_load!(format!("{p}/{b}/{ev} PIDs"), bv.load_ev_pids(ev));
                must_load!(format!("{p}/{b}/{ev} DTCs"), bv.load_ev_dtcs(ev));
                must_load!(format!("{p}/{b}/{ev} Adapts"), bv.load_ev_adapts(ev));
                must_load!(format!("{p}/{b}/{ev} Coding"), bv.load_ev_coding(ev));
                must_load!(
                    format!("{p}/{b}/{ev} FreezeFrame"),
                    bv.load_ev_freezeframe(ev)
                );
                must_load!(
                    format!("{p}/{b}/{ev} BasicSettings"),
                    bv.load_ev_basic_settings(ev)
                );
                must_load!(
                    format!("{p}/{b}/{ev} OutputTests"),
                    bv.load_ev_output_tests(ev)
                );
            }
        }
    }
    assert!(loaded > 100, "expected many sections loaded, got {loaded}");
    eprintln!(
        "packed_runtime_zip_loads: {loaded} sections decoded from {}",
        zip.display()
    );
}
