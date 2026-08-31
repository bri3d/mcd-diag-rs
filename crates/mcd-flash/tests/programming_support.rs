//! Which base variants a real data set says can be programmed.
//!
//! The diagnostics GUI offers its Flash tab exactly where
//! `supports_programming` holds, so this pins that gate against shipped
//! catalogs rather than a synthetic one. Reads `$MCD_ROOT`, else
//! `dist/MCD_Data_Output[.zip]`, and skips when there is none — like every
//! other test wanting a locally-supplied data set.

use std::path::Path;

use mcd_db::index::McdIndex;
use mcd_flash::supports_programming;

/// Modules known to carry the programming services. If one of these stops
/// qualifying, the GUI has silently lost its Flash tab for that module.
const EXPECT_FLASHABLE: &[&str] = &["BV_EnginContrModul1UDS"];

fn open_index() -> Option<McdIndex> {
    let from_env = std::env::var("MCD_ROOT").ok();
    let candidates: Vec<&str> = match from_env.as_deref() {
        Some(path) => vec![path],
        None => vec![
            "../../dist/MCD_Data_Output.zip",
            "../../dist/MCD_Data_Output",
        ],
    };
    for candidate in candidates {
        let path = Path::new(candidate);
        if !path.exists() {
            continue;
        }
        // `scan` is directory-only; a ZIP opened as a directory indexes
        // nothing at all rather than failing.
        let opened = if path.is_dir() {
            McdIndex::scan(path)
        } else {
            McdIndex::open_zip(path)
        };
        return match opened {
            Ok(index) => Some(index),
            Err(e) => panic!("{candidate}: {e}"),
        };
    }
    println!("SKIPPED: no MCD_ROOT and no dist/MCD_Data_Output[.zip] — run `just package-data`");
    None
}

#[test]
fn the_programming_gate_holds_on_a_real_catalog() {
    let Some(index) = open_index() else { return };

    let mut flashable = 0usize;
    let mut total = 0usize;
    // A data set extracted before `WANTED_SEMANTICS` was widened carries only
    // `FAULTCLEAR`. That is a stale data set, not a code regression, so it is
    // told apart from a catalog that has the semantics but no longer matches.
    let mut any_programming_semantic = false;
    let mut seen_expected = Vec::new();

    for platform in index.platforms.values() {
        for (name, bv) in &platform.base_variants {
            let Some(Ok(services)) = bv.load_services() else {
                continue;
            };
            total += 1;
            any_programming_semantic |= services
                .services
                .iter()
                .any(|s| matches!(s.semantic.as_str(), "SESSION" | "DOWNLOAD" | "SECURITY"));
            if supports_programming(&services) {
                flashable += 1;
                if EXPECT_FLASHABLE.contains(&name.as_str()) {
                    seen_expected.push(name.clone());
                }
            }
        }
    }

    assert!(total > 0, "the data set carries no Services section");
    if !any_programming_semantic {
        println!(
            "SKIPPED: this data set's {total} catalogs carry only fault-clear services — \
             it predates the widened service extraction; re-run `just package-data`"
        );
        return;
    }

    assert!(
        flashable > 0,
        "no base variant of {total} qualifies for programming — the service \
         lookups no longer match the shipped catalogs"
    );
    for wanted in EXPECT_FLASHABLE {
        assert!(
            seen_expected.iter().any(|n| n == wanted),
            "{wanted} is expected to be flashable but was not found to be"
        );
    }
    println!("{flashable} of {total} base variants are programmable");
}
