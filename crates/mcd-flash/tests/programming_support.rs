//! Pins `supports_programming` (the Flash-tab gate) against shipped catalogs.
//! Reads `$MCD_ROOT`, else `dist/MCD_Data_Output[.zip]`; skips when absent.

use mcd_flash::supports_programming;

mod common;
use common::open_index;

/// Modules known to carry the programming services. If one of these stops
/// qualifying, the GUI has silently lost its Flash tab for that module.
const EXPECT_FLASHABLE: &[&str] = &["BV_EnginContrModul1UDS"];

#[test]
fn the_programming_gate_holds_on_a_real_catalog() {
    let Some(index) = open_index() else { return };

    let mut flashable = 0usize;
    let mut total = 0usize;
    // Old extract with only FAULTCLEAR: stale data, not a regression — skip.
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
