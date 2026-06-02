//! Phase 5 validation (Routing) — regenerate every platform's CAN routing
//! table and diff against the reference `MCD_Data_Output/Routing/*/routing.json`:
//!
//! ```text
//! cargo test -p mcd-extract --release --test routing -- --ignored --nocapture
//! ```

use std::path::{Path, PathBuf};

use mcd_extract::{extract_routing, Project};
use serde_json::{json, Value as J};

fn rewrite_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

#[test]
#[ignore = "depends on the external Input/MCD_Data_Output trees"]
fn routing_matches_reference() {
    let root = rewrite_root();
    let input = root.join("Input");
    assert!(input.is_dir(), "Input not found: {}", input.display());

    let mut platforms = 0usize;
    let mut matched = 0usize;
    let mut problems: Vec<String> = Vec::new();

    for platform in sorted_dirs(&input) {
        platforms += 1;
        let plat = platform.file_name().unwrap().to_string_lossy().into_owned();
        let project = Project::open(&platform).expect("open project");

        // Build this platform's address table from the raw pools.
        let mut addresses = serde_json::Map::new();
        for bv in bv_pools(&platform) {
            let pool_id = bv.file_stem().unwrap().to_string_lossy().into_owned();
            match extract_routing(&project, &pool_id) {
                Ok(entry) => {
                    let hex = |v: Option<u32>| match v {
                        Some(n) => J::String(format!("{n:#X}")),
                        None => J::Null,
                    };
                    addresses.insert(
                        entry.bv_name,
                        json!({ "tx": hex(entry.tx), "rx": hex(entry.rx) }),
                    );
                }
                Err(e) => problems.push(format!("{plat}/{pool_id}: {e}")),
            }
        }
        let generated = json!({ "platform": plat, "addresses": addresses });

        // Compare against the reference routing.json.
        let ref_path = root.join("MCD_Data_Output/Routing").join(&plat).join("routing.json");
        let reference: J = match std::fs::read_to_string(&ref_path) {
            Ok(text) => serde_json::from_str(&text).expect("parse reference routing.json"),
            Err(_) => {
                problems.push(format!("{plat}: no reference routing.json"));
                continue;
            }
        };
        for (bv, addr) in reference["addresses"].as_object().expect("addresses object") {
            match generated["addresses"].get(bv) {
                Some(gen) if gen == addr => matched += 1,
                Some(gen) => problems.push(format!("{plat}/{bv}: reference {addr} != generated {gen}")),
                None => problems.push(format!("{plat}/{bv}: missing in generated")),
            }
        }
    }

    eprintln!("matched {matched} base-variant CAN addresses across {platforms} platforms");
    eprintln!("problems: {}", problems.len());
    for p in problems.iter().take(40) {
        eprintln!("  {p}");
    }
    assert!(problems.is_empty(), "{} routing problem(s)", problems.len());
    assert!(matched > 0, "no addresses matched — wrong paths?");
}

fn sorted_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    v.sort();
    v
}

fn bv_pools(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".bv.db"))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}
