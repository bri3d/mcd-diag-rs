//! Integration tests against the all-JSON `MCD_Data_Output` data set
//! produced by `mcd-db-processor`.
//!
//! These tests are silently skipped when the data set isn't present (so CI
//! still passes), and exercised on the maintainer's machine where it lives
//! at `mcd-db-processor/dist/MCD_Data_Output[.zip]` — a sibling of the
//! `mqb-diag-rs` repo.

use std::path::PathBuf;

use mcd_db::codec::{decode_did, DecodedValue};
use mcd_db::index::{BaseVariantIndex, McdIndex};
use mcd_db::patterns::{match_variant, parse_pattern};
use mcd_db::routing::RoutingCache;

/// Walk upwards from the working directory looking for
/// `mcd-db-processor/dist/<name>` (robust to `cargo test -p ...` and
/// `cargo test --workspace`).
fn find_artifact(name: &str) -> Option<PathBuf> {
    let mut here = std::env::current_dir().ok()?;
    for _ in 0..8 {
        let candidate = here.join("mcd-db-processor").join("dist").join(name);
        if candidate.exists() {
            return Some(candidate);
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
    let Some(root) = mcd_root() else {
        eprintln!("skip: MCD_Data_Output not found");
        return;
    };
    let idx = McdIndex::scan(&root).expect("scan");
    assert!(!idx.platforms.is_empty(), "no platforms indexed");
    let total_bvs: usize = idx.platforms.values().map(|p| p.base_variants.len()).sum();
    assert!(total_bvs > 50, "expected many base variants, got {total_bvs}");
}

#[test]
fn loads_a_bv_mwb_json() {
    let Some(root) = mcd_root() else { return };
    let idx = McdIndex::scan(&root).unwrap();
    let (_, bv) = first_bv_with_pids(&idx).expect("at least one BV with PIDs");
    let mwb = bv
        .load_bv_pids()
        .expect("BV PIDs indexed")
        .expect("MWB BV parse");
    assert!(!mwb.dids.is_empty(), "expected a non-empty BV DID table");
}

#[test]
fn decodes_a_did_end_to_end() {
    let Some(root) = mcd_root() else { return };
    let idx = McdIndex::scan(&root).unwrap();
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
    assert!(!rows.is_empty(), "decoder produced no rows for DID 0x{did:04X}");
    for r in &rows {
        if let DecodedValue::Error(msg) = &r.value {
            panic!("decode error on DID 0x{did:04X}: {} ({msg})", r.name);
        }
    }
}

#[test]
fn routing_resolves_from_table() {
    let Some(root) = mcd_root() else { return };
    let idx = McdIndex::scan(&root).unwrap();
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
    let Some(root) = mcd_root() else { return };
    let idx = McdIndex::scan(&root).unwrap();
    // Find a BV that actually has pattern files.
    let bv = idx
        .platforms
        .values()
        .flat_map(|p| p.base_variants.values())
        .find(|bv| !bv.load_patterns().is_empty())
        .expect("at least one BV with patterns");
    let patterns = bv.load_patterns();
    let first = &patterns[0];
    assert!(!first.matching.is_empty(), "pattern has no matching entries");
    let id = &first.matching[0].odx_file_identifier;
    let ver = &first.matching[0].odx_file_version;
    assert!(match_variant(&patterns, id, ver).is_some(), "self-match failed");
    assert!(
        match_variant(&patterns, id, "doesnotexist").is_some(),
        "identifier-only fallback failed"
    );
}

#[test]
fn loads_every_section_for_one_ev() {
    let Some(root) = mcd_root() else { return };
    let idx = McdIndex::scan(&root).unwrap();
    // Pick the first EV that exists and load each of its sections; a section
    // the EV simply lacks yields `None` (fine), a parse error yields
    // `Some(Err)` (a failure).
    for platform in idx.platforms.values() {
        for bv in platform.base_variants.values() {
            let Some(ev) = bv.ev_pids.keys().next() else { continue };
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
    let Some(root) = mcd_root() else {
        eprintln!("skip: MCD_Data_Output not found");
        return;
    };
    let idx = McdIndex::scan(&root).expect("scan");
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
            for ev in bv.ev_pids.keys() {
                check!(format!("{p}/{b}/{ev} PIDs"), bv.load_ev_pids(ev));
                check!(format!("{p}/{b}/{ev} DTCs"), bv.load_ev_dtcs(ev));
                check!(format!("{p}/{b}/{ev} Adapts"), bv.load_ev_adapts(ev));
                check!(format!("{p}/{b}/{ev} Coding"), bv.load_ev_coding(ev));
                check!(format!("{p}/{b}/{ev} FreezeFrame"), bv.load_ev_freezeframe(ev));
                check!(format!("{p}/{b}/{ev} BasicSettings"), bv.load_ev_basic_settings(ev));
                check!(format!("{p}/{b}/{ev} OutputTests"), bv.load_ev_output_tests(ev));
            }
            // Patterns: `load_patterns` swallows errors, so parse each file
            // directly to surface any deserialization failure.
            if let Some(dir) = &bv.patterns_dir {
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
        errors.iter().take(40).cloned().collect::<Vec<_>>().join("\n"),
    );
}
