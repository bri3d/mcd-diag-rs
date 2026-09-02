//! Integration tests against a real `MCD_Data_Output` data set.
//!
//! These tests are silently skipped when the data set isn't present (so CI
//! still passes), and exercised on the maintainer's machine where
//! `just package-data` leaves it at `dist/MCD_Data_Output[.zip]`. Either form
//! works — see [`index`].

use std::path::{Path, PathBuf};

use mcd_db::codec::{decode_did, DecodedValue};
use mcd_db::index::{BaseVariantIndex, McdIndex, Section};
use mcd_db::patterns::{match_variant, parse_pattern};
use mcd_db::routing::RoutingCache;

/// Walk upwards from the working directory looking for `dist/<name>` — where
/// `just package-data` stages the data set — robust to `cargo test -p ...`
/// and `cargo test --workspace`. The `mcd-db-processor/dist/` path is the
/// pre-split layout, still probed so an older checkout keeps working.
fn find_artifact(name: &str) -> Option<PathBuf> {
    let mut here = std::env::current_dir().ok()?;
    for _ in 0..8 {
        for prefix in [Path::new("dist"), Path::new("mcd-db-processor/dist")] {
            let candidate = here.join(prefix).join(name);
            if candidate.exists() {
                return Some(candidate);
            }
        }
        if !here.pop() {
            break;
        }
    }
    None
}

fn mcd_root() -> Option<PathBuf> {
    find_artifact("MCD_Data_Output").filter(|p| p.is_dir())
}

fn data_zip() -> Option<PathBuf> {
    find_artifact("MCD_Data_Output.zip").filter(|p| p.is_file())
}

/// An index over whichever form of the data set is on disk — the loose
/// `mcd-extract` tree if it's there, else the packed runtime ZIP.
///
/// The ZIP is what `just package-data` actually leaves behind, so preferring
/// only the loose tree meant these tests silently skipped on a normal machine.
/// `McdIndex` behaves identically against either source, which is the whole
/// point of `McdSource` — so every test below can take either.
fn index() -> Option<McdIndex> {
    if let Some(root) = mcd_root() {
        return Some(McdIndex::scan(&root).expect("scan loose tree"));
    }
    let zip = data_zip()?;
    Some(McdIndex::open_zip(&zip).expect("open ZIP"))
}

/// The first base variant (across all platforms) that has a BV PIDs file.
fn first_bv_with_pids(idx: &McdIndex) -> Option<(&str, &BaseVariantIndex)> {
    for platform in idx.platforms.values() {
        for bv in platform.base_variants.values() {
            if bv.bv_pids_path.is_some() {
                return Some((platform.name.as_str(), bv));
            }
        }
    }
    None
}

#[test]
fn index_scans_platforms() {
    let Some(idx) = index() else {
        eprintln!("skip: no MCD_Data_Output tree or ZIP found");
        return;
    };
    assert!(!idx.platforms.is_empty(), "no platforms indexed");
    let total_bvs: usize = idx.platforms.values().map(|p| p.base_variants.len()).sum();
    assert!(
        total_bvs > 50,
        "expected many base variants, got {total_bvs}"
    );
}

#[test]
fn loads_a_bv_mwb_json() {
    let Some(idx) = index() else { return };
    let (_, bv) = first_bv_with_pids(&idx).expect("at least one BV with PIDs");
    let mwb = bv
        .load_bv_pids()
        .expect("BV PIDs indexed")
        .expect("MWB BV parse");
    assert!(!mwb.dids.is_empty(), "expected a non-empty BV DID table");
}

#[test]
fn decodes_a_did_end_to_end() {
    let Some(idx) = index() else { return };
    let (_, bv) = first_bv_with_pids(&idx).expect("a BV with PIDs");
    let mwb = bv.load_bv_pids().unwrap().expect("BV MWB load");

    // Pick a small fixed-size DID so a zeroed payload is plausible.
    let Some((did, def)) = mwb
        .dids
        .iter()
        .find(|(_, d)| d.structure.byte_size == Some(1) && !d.structure.parameters.is_empty())
    else {
        eprintln!("skip: no 1-byte DID in the chosen BV");
        return;
    };
    let rows = decode_did(def, &[0u8]);
    assert!(
        !rows.is_empty(),
        "decoder produced no rows for DID 0x{did:04X}"
    );
    for r in &rows {
        if let DecodedValue::Error(msg) = &r.value {
            panic!("decode error on DID 0x{did:04X}: {} ({msg})", r.name);
        }
    }
}

#[test]
fn routing_resolves_from_table() {
    let Some(idx) = index() else { return };
    let (platform, bv) = first_bv_with_pids(&idx).expect("a BV");
    // Resolution reads `Routing/<platform>/routing.json`; a listed BV yields
    // its real addresses, an unlisted one the ECM defaults — either way
    // `get` returns a valid pair without panicking.
    let cache = RoutingCache::new();
    let addr = cache.get(&idx.source, platform, &bv.name);
    assert!(addr.tx != 0 && addr.rx != 0, "resolved {addr:?}");
}

#[test]
fn loads_patterns_and_matches() {
    let Some(idx) = index() else { return };
    // Find a BV that actually has pattern files.
    let bv = idx
        .platforms
        .values()
        .flat_map(|p| p.base_variants.values())
        .find(|bv| !bv.load_patterns().is_empty())
        .expect("at least one BV with patterns");
    let patterns = bv.load_patterns();
    let first = &patterns[0];
    assert!(
        !first.matching.is_empty(),
        "pattern has no matching entries"
    );
    let id = &first.matching[0].odx_file_identifier;
    let ver = &first.matching[0].odx_file_version;
    assert!(
        match_variant(&patterns, id, ver).is_some(),
        "self-match failed"
    );
    assert!(
        match_variant(&patterns, id, "doesnotexist").is_some(),
        "identifier-only fallback failed"
    );
}

#[test]
fn loads_every_section_for_one_ev() {
    let Some(idx) = index() else { return };
    // Pick the first EV that exists and load each of its sections; a section
    // the EV simply lacks yields `None` (fine), a parse error yields
    // `Some(Err)` (a failure).
    for platform in idx.platforms.values() {
        for bv in platform.base_variants.values() {
            let Some(ev) = bv.ev_pids.keys().next() else {
                continue;
            };
            if let Some(r) = bv.load_ev_pids(ev) {
                r.expect("EV PIDs parse");
            }
            if let Some(r) = bv.load_ev_dtcs(ev) {
                r.expect("EV DTCs parse");
            }
            if let Some(r) = bv.load_ev_adapts(ev) {
                r.expect("EV adapts parse");
            }
            if let Some(r) = bv.load_ev_coding(ev) {
                r.expect("EV coding parse");
            }
            if let Some(r) = bv.load_ev_freezeframe(ev) {
                r.expect("EV freeze frame parse");
            }
            if let Some(r) = bv.load_ev_basic_settings(ev) {
                r.expect("EV basic settings parse");
            }
            if let Some(r) = bv.load_ev_output_tests(ev) {
                r.expect("EV output tests parse");
            }
            return; // one EV is enough for the quick test
        }
    }
}

/// The packed `MCD_Data_Output.zip` indexes and loads exactly like the loose
/// directory tree.  Skipped when the ZIP hasn't been built.
#[test]
fn zip_data_set_loads_like_directory() {
    let Some(zip) = data_zip() else {
        eprintln!("skip: MCD_Data_Output.zip not found");
        return;
    };
    let idx = McdIndex::open_zip(&zip).expect("open ZIP");
    assert!(idx.source.is_zip());
    assert!(!idx.platforms.is_empty(), "no platforms in ZIP index");
    let (_, bv) = first_bv_with_pids(&idx).expect("a BV with PIDs in the ZIP");
    let mwb = bv
        .load_bv_pids()
        .expect("BV PIDs indexed")
        .expect("MWB BV parse from ZIP");
    assert!(!mwb.dids.is_empty(), "empty BV DID table from ZIP");
}

/// The regression oracle: load **every** section file of **every** ECU
/// variant across **every** platform and assert zero deserialization
/// errors.  Slow (the loose tree is multi-GB) — run with `--ignored`.
#[test]
#[ignore = "slow: loads every section of every EV across all platforms"]
fn full_tree_loads() {
    let Some(idx) = index() else {
        eprintln!("skip: no MCD_Data_Output tree or ZIP found");
        return;
    };
    let mut errors: Vec<String> = Vec::new();
    let mut files = 0usize;

    macro_rules! check {
        ($label:expr, $opt:expr) => {
            if let Some(result) = $opt {
                files += 1;
                if let Err(e) = result {
                    errors.push(format!("{}: {e}", $label));
                }
            }
        };
    }

    for platform in idx.platforms.values() {
        for bv in platform.base_variants.values() {
            let p = &platform.name;
            let b = &bv.name;
            check!(format!("{p}/{b} BV-PIDs"), bv.load_bv_pids());
            check!(format!("{p}/{b} BV-FreezeFrame"), bv.load_bv_freezeframe());
            for ev in bv.ev_pids.keys() {
                check!(format!("{p}/{b}/{ev} PIDs"), bv.load_ev_pids(ev));
                check!(format!("{p}/{b}/{ev} DTCs"), bv.load_ev_dtcs(ev));
                check!(format!("{p}/{b}/{ev} Adapts"), bv.load_ev_adapts(ev));
                check!(format!("{p}/{b}/{ev} Coding"), bv.load_ev_coding(ev));
                check!(
                    format!("{p}/{b}/{ev} FreezeFrame"),
                    bv.load_ev_freezeframe(ev)
                );
                check!(
                    format!("{p}/{b}/{ev} BasicSettings"),
                    bv.load_ev_basic_settings(ev)
                );
                check!(
                    format!("{p}/{b}/{ev} OutputTests"),
                    bv.load_ev_output_tests(ev)
                );
            }
            // Patterns: `load_patterns` swallows errors, so parse each file
            // directly to surface any deserialization failure.
            if let Some(dir) = bv.section_dir(Section::Patterns) {
                let (names, _) = idx.source.list(dir);
                for name in names {
                    if !name.starts_with("PAT_")
                        || !(name.ends_with(".json") || name.ends_with(".postcard"))
                    {
                        continue;
                    }
                    let rel = format!("{dir}/{name}");
                    files += 1;
                    match idx.source.read(&rel) {
                        Ok(bytes) => {
                            if let Err(e) = parse_pattern(&bytes, &rel) {
                                errors.push(format!("{rel}: {e}"));
                            }
                        }
                        Err(e) => errors.push(format!("{rel}: read: {e}")),
                    }
                }
            }
        }
    }

    eprintln!("loaded {files} section files; {} error(s)", errors.len());
    assert!(
        errors.is_empty(),
        "section load failures ({}):\n{}",
        errors.len(),
        errors
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n"),
    );
}

/// The gateway installation list end to end: build the catalog from a real
/// gateway's record definitions, join a synthetic all-ones payload, and check
/// that named nodes resolve to base variants through the routing table.
///
/// Skipped when the data set isn't present.
#[test]
fn gateway_installation_list_builds_and_resolves() {
    use mcd_db::installation::{InstallationCatalog, NodeResolver, PRESENT};
    use mcd_db::model::DidDef;
    use std::collections::BTreeMap;

    let Some(idx) = index() else {
        eprintln!("skip: no MCD_Data_Output tree or ZIP found");
        return;
    };

    // Any platform's gateway will do.
    let Some((platform, bv)) = idx.platforms.values().find_map(|p| {
        p.base_variants
            .get("BV_GatewUDS")
            .map(|bv| (p.name.as_str(), bv))
    }) else {
        eprintln!("skip: no BV_GatewUDS in the data set");
        return;
    };

    // Every EV of the gateway, so a variant using the generic
    // "ECU present Bit N" shape doesn't decide the test.
    let mut catalog = InstallationCatalog::default();
    for ev in bv.ev_pids.keys() {
        let Some(Ok(mwb)) = bv.load_ev_pids(ev) else {
            continue;
        };
        let adapts = match bv.load_ev_adapts(ev) {
            Some(Ok(v)) => v,
            _ => Vec::new(),
        };
        let from_mwb: BTreeMap<u16, &DidDef> = mwb.dids.iter().map(|(d, def)| (*d, def)).collect();
        let from_adapts: BTreeMap<u16, &DidDef> =
            adapts.iter().map(|def| (def.did_u16(), def)).collect();
        let built = InstallationCatalog::build([&from_mwb, &from_adapts]);
        if built.nodes.len() > catalog.nodes.len() {
            catalog = built;
        }
    }
    assert!(
        !catalog.is_empty(),
        "{platform}: gateway published no node tables"
    );
    assert!(
        catalog.nodes.len() > 100,
        "{platform}: only {} nodes — expected a full 255-entry table",
        catalog.nodes.len()
    );

    // An all-ones payload marks every node present, so every row decodes.
    let responses: BTreeMap<u16, Vec<u8>> = catalog
        .columns
        .iter()
        .map(|c| (c.did, vec![0xFFu8; 256]))
        .collect();
    let table =
        mcd_db::routing::load_routing(&idx.source, platform).expect("platform routing table");
    let resolver = NodeResolver::new(&table);
    let rows = catalog.join(&responses, Some(&resolver));

    assert_eq!(rows.len(), catalog.nodes.len());
    // A table that decodes *nothing* is one whose layout we failed to
    // recognise; it would render as a column of dashes. (A table can fall a
    // node or two short of the union legitimately — a `PerNode` table omits
    // the gateway's own bit-16 slot while a `Repeating` one covers all 256.)
    for c in &catalog.columns {
        let filled = rows.iter().filter(|r| r.cells.contains_key(&c.did)).count();
        assert!(
            filled > 0,
            "{platform}: 0x{:04X} ({}) decoded no nodes — unrecognised table layout",
            c.did,
            c.label
        );
    }
    // And between them the tables describe every node in the catalog.
    assert!(
        rows.iter().all(|r| !r.cells.is_empty()),
        "{platform}: some nodes decoded from no table at all"
    );
    // All-ones means every bit set, so nothing may read as absent.
    assert!(
        rows.iter().all(|r| r.flag(PRESENT) != Some(false)),
        "{platform}: all-ones decoded as not-present"
    );

    let named = rows.iter().filter(|r| r.name.is_some()).count();
    let resolved = rows.iter().filter(|r| r.base_variant.is_some()).count();
    eprintln!(
        "{platform}: {} nodes, {named} named, {resolved} resolved to a BV",
        rows.len()
    );
    // The gateway is always in the table and always resolves — to itself.
    let gateway = rows
        .iter()
        .find(|r| r.base_variant.as_deref() == Some("BV_GatewUDS"))
        .unwrap_or_else(|| panic!("{platform}: the gateway did not resolve to its own BV"));
    assert!(gateway.addresses.expect("gateway addresses").tx != 0);
    assert!(
        resolved >= 10,
        "{platform}: only {resolved} nodes resolved to a base variant"
    );
}

/// The naming path, which the sweep above may not reach: an MQB platform whose
/// gateway tables *do* carry `SFT…` ids per node. Guards the join from node to
/// ODIS module name to base variant end to end.
///
/// Skipped when the data set is absent or has no VW37X.
#[test]
fn vw37x_gateway_names_and_resolves_its_nodes() {
    use mcd_db::installation::{InstallationCatalog, NodeResolver, PRESENT};
    use mcd_db::model::DidDef;
    use std::collections::BTreeMap;

    let Some(idx) = index() else {
        eprintln!("skip: no MCD_Data_Output tree or ZIP found");
        return;
    };
    let Some(bv) = idx.base_variant("VW37X", "BV_GatewUDS") else {
        eprintln!("skip: VW37X/BV_GatewUDS not in this data set");
        return;
    };

    // The EV whose tables name the most nodes.
    let mut best = InstallationCatalog::default();
    let mut best_named = 0usize;
    for ev in bv.ev_pids.keys() {
        let Some(Ok(mwb)) = bv.load_ev_pids(ev) else {
            continue;
        };
        let adapts = match bv.load_ev_adapts(ev) {
            Some(Ok(v)) => v,
            _ => Vec::new(),
        };
        let from_mwb: BTreeMap<u16, &DidDef> = mwb.dids.iter().map(|(d, f)| (*d, f)).collect();
        let from_adapts: BTreeMap<u16, &DidDef> = adapts.iter().map(|f| (f.did_u16(), f)).collect();
        let built = InstallationCatalog::build([&from_mwb, &from_adapts]);
        let named = built.nodes.values().filter(|n| n.name.is_some()).count();
        if named > best_named {
            best_named = named;
            best = built;
        }
    }
    assert!(
        best_named > 50,
        "VW37X gateway named only {best_named} nodes"
    );

    let table = mcd_db::routing::load_routing(&idx.source, "VW37X").expect("VW37X routing");
    let resolver = NodeResolver::new(&table);
    let responses: BTreeMap<u16, Vec<u8>> = best
        .columns
        .iter()
        .map(|c| (c.did, vec![0xFFu8; 256]))
        .collect();
    let rows = best.join(&responses, Some(&resolver));

    let by_node = |n: u8| rows.iter().find(|r| r.node == n).expect("node present");
    // Node 0x76 is the engine — via its SFT id, *not* 0x700 + 0x76.
    let engine = by_node(0x76);
    assert_eq!(engine.name.as_deref(), Some("Engine electronics"));
    assert_eq!(
        engine.base_variant.as_deref(),
        Some("BV_EnginContrModul1UDS")
    );
    assert_eq!(engine.addresses.unwrap().tx, 0x7E0);
    // Node 0x0E is the BCM, on the plain 0x700 + node rule.
    assert_eq!(
        by_node(0x0E).base_variant.as_deref(),
        Some("BV_CentrElectUDS")
    );
    // Node 0xE0 collides with the engine's request id under that rule and
    // must not claim it.
    assert_eq!(
        by_node(0xE0).base_variant,
        None,
        "node 0xE0 stole the engine's id"
    );
    // The gateway's own row decodes (the bit-0 / bit-16 quirk).
    assert_eq!(by_node(0x10).flag(PRESENT), Some(true));

    let resolved = rows.iter().filter(|r| r.base_variant.is_some()).count();
    eprintln!(
        "VW37X: {} nodes, {best_named} named, {resolved} resolved",
        rows.len()
    );
    assert!(resolved >= 50, "VW37X resolved only {resolved} nodes");
}

/// The layer stack decides the fault clear: the ECM's four parent layers all
/// decline to inherit `DiagnServi_ClearDiagnInfor`, leaving only OBD mode
/// `04`, functionally addressed. The BCM inherits it and keeps `14 FF FF FF`.
#[test]
fn vw37x_fault_clears_match_the_layer_stack() {
    use mcd_db::model::Addressing;
    use mcd_db::services::clear_requests;

    let Some(idx) = index() else {
        eprintln!("skip: no MCD_Data_Output tree or ZIP found");
        return;
    };
    let Some(platform) = idx.platform("VW37X") else {
        eprintln!("skip: data set has no VW37X");
        return;
    };
    let clears = |bv: &str| {
        let bv = platform
            .base_variants
            .get(bv)
            .expect("base variant present");
        let Some(file) = bv.load_services() else {
            panic!("no Services file — re-run `just package-data`");
        };
        clear_requests(&file.expect("services parse"))
    };

    let ecm = clears("BV_EnginContrModul1UDS");
    assert_eq!(
        ecm.len(),
        1,
        "ECM should have exactly one fault clear: {ecm:?}"
    );
    assert_eq!(ecm[0].request, vec![0x04]);
    assert_eq!(ecm[0].addressing, Addressing::Functional);

    // Sorts ahead of the functional one, so a plain "Clear DTCs" hits only
    // this module.
    let bcm = clears("BV_CentrElectUDS");
    assert_eq!(bcm[0].request, vec![0x14, 0xFF, 0xFF, 0xFF]);
    assert_eq!(bcm[0].addressing, Addressing::Physical);
    assert!(bcm.iter().any(|c| c.request == vec![0x04]));

    // The transmission inherits only the WWH-OBD emissions-group form.
    let tcm = clears("BV_TransContrModulUDS");
    assert_eq!(tcm[0].request, vec![0x14, 0xFF, 0xFF, 0x33]);
    assert_eq!(tcm[0].addressing, Addressing::Physical);
}
