//! Request encoding against real MCD service definitions.
//!
//! Point `MCD_FLASH_SERVICES` at a `SVC_*.json` (or `.postcard`) service
//! catalog to run; the test skips when it is unset, so a clean checkout still
//! passes. Generate one with:
//!
//! ```text
//! mcd-extract extract ../VWMCD --platform VW37X --out /tmp/out
//! MCD_FLASH_SERVICES=/tmp/out/Services/VW37X/BV_EnginContrModul1UDS/SVC_BV_EnginContrModul1UDS.json
//! ```

use mcd_flash::{FlashContainer, FlashPlan, Sequence};

#[macro_use]
mod common;
use common::{LEGACY, MODERN};

fn plan(xml: &str) -> FlashPlan {
    FlashPlan::build(&FlashContainer::parse(xml).unwrap(), None).unwrap()
}

#[test]
fn legacy_requests() {
    let services = services_or_skip!();
    let plan = plan(LEGACY);
    let seq = Sequence::new(&plan, &services);

    // 10 02 — DiagnosticSessionControl, programming session.
    assert_eq!(seq.programming_session().unwrap(), [0x10, 0x02]);
    // 10 03 — extended session.
    assert_eq!(seq.extended_session().unwrap(), [0x10, 0x03]);
    // 3E 00 — TesterPresent, zero sub-function.
    assert_eq!(seq.tester_present().unwrap(), [0x3E, 0x00]);
    // 31 01 0203 — check programming preconditions.
    assert_eq!(
        seq.check_programming_preconditions().unwrap(),
        [0x31, 0x01, 0x02, 0x03]
    );
    // 31 01 FF01 — check programming dependencies.
    assert_eq!(
        seq.check_programming_dependencies().unwrap(),
        [0x31, 0x01, 0xFF, 0x01]
    );
    // 27 11 / 27 12 — SecurityAccess.
    assert_eq!(seq.request_seed(0x11).unwrap(), [0x27, 0x11]);
    assert_eq!(
        seq.send_key(0x12, vec![1, 2, 3, 4]).unwrap(),
        [0x27, 0x12, 1, 2, 3, 4]
    );

    let erase_step = &plan.steps[1];
    let data_step = &plan.steps[2];

    // 31 01 FF00 <alfid 0x01> <1-byte address> — LFID_EM is 0, so no size.
    assert_eq!(
        seq.erase(erase_step).unwrap(),
        [0x31, 0x01, 0xFF, 0x00, 0x01, 0x01]
    );

    // 34 <dfi AA> <alfid 0x41> <1-byte addr> <4-byte size>.
    assert_eq!(
        seq.request_download(data_step).unwrap(),
        [0x34, 0xAA, 0x41, 0x01, 0x00, 0x01, 0xFE, 0x00]
    );

    // 31 01 0202 <alfid 0x01> <addr> <2-byte record length> <record>.
    // The length key is filled from the record, which is signature||checksum.
    assert_eq!(
        seq.check_memory(data_step).unwrap().unwrap(),
        [
            0x31, 0x01, 0x02, 0x02, 0x01, 0x01, 0x00, 0x08, 0xAA, 0xBB, 0xCC, 0xDD, 0xE3, 0xB4,
            0xA4, 0x8C
        ]
    );

    // The driver block declares no checksum or signature, so no checkMemory.
    assert!(seq.check_memory(&plan.steps[0]).unwrap().is_none());
}

#[test]
fn modern_requests_omit_the_check_address() {
    let services = services_or_skip!();
    let plan = plan(MODERN);
    let seq = Sequence::new(&plan, &services);
    let step = &plan.steps[0];

    // 34 AA 41 01 000FFF00 — same download shape, 1 048 320 announced.
    assert_eq!(
        seq.request_download(step).unwrap(),
        [0x34, 0xAA, 0x41, 0x01, 0x00, 0x0F, 0xFF, 0x00]
    );

    // At 2.0.0 the check formats are zero, so address and size encode to
    // nothing. This catalog's checkMemory is the pre-2.0 service, so the
    // (zero) ALFID byte still appears; a 2.0 service omits it.
    assert_eq!(
        seq.check_memory(step).unwrap().unwrap(),
        [0x31, 0x01, 0x02, 0x02, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00]
    );

    // AFID_EM is still 1 here, so erase addresses one byte.
    assert_eq!(
        seq.erase(step).unwrap(),
        [0x31, 0x01, 0xFF, 0x00, 0x01, 0x01]
    );
}
