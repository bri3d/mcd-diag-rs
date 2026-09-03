//! The pre-programming steps against a real catalog: precondition-list
//! decoding (the `$04` retry needs exactly one identifiable entry) and the
//! bus-quieting requests. Reads `$MCD_ROOT`, else `dist/MCD_Data_Output[.zip]`;
//! skips when absent.

use mcd_flash::{
    Alfids, FlashPlan, FormatId, Sequence, ServiceCatalog, SpecVersion, READINESS_CODE_NOT_RESET,
};

mod common;
use common::open_index;

/// A base variant whose protocol layer declares the generic precondition
/// routine — every UDS engine controller does.
const ENGINE: &str = "BV_EnginContrModul1UDS";

#[test]
fn the_precondition_list_decodes_to_database_names() {
    let Some(index) = open_index() else { return };

    let mut checked = 0usize;
    for platform in index.platforms.values() {
        let Some(bv) = platform.base_variants.get(ENGINE) else {
            continue;
        };
        let Some(Ok(services)) = bv.load_services() else {
            continue;
        };
        let seq = ServiceCatalog::new(&services);
        let Some(code) = seq.precondition_code(READINESS_CODE_NOT_RESET) else {
            println!(
                "SKIPPED: catalog has no precondition response DOP; re-run `just package-data`"
            );
            return;
        };
        let code = code as u8;

        // 71 01 0203 — the routine echo alone is the all-clear.
        assert_eq!(seq.preconditions(&[0x71, 0x01, 0x02, 0x03]), Ok(Vec::new()));

        let one = seq
            .preconditions(&[0x71, 0x01, 0x02, 0x03, code])
            .expect("decodable");
        assert_eq!(one.len(), 1, "one trailing byte is one precondition");
        assert_eq!(
            one[0].code,
            seq.precondition_code(READINESS_CODE_NOT_RESET),
            "the retry matches on the code, so it must survive the decode"
        );
        // The name is for the user, and comes back translated where ODIS has
        // a translation — which is why the retry does not compare on it.
        assert!(!one[0].name.is_empty());

        // Two entries: not the recoverable case, and both must be listed.
        let two = seq
            .preconditions(&[0x71, 0x01, 0x02, 0x03, code, code])
            .expect("decodable");
        assert_eq!(two.len(), 2, "each list entry is one precondition");
        checked += 1;
    }

    assert!(
        checked > 0,
        "no platform in this data set carries {ENGINE} with a service catalog"
    );
}

/// A plan with no blocks — enough to build the requests that depend only on
/// the ECU's services.
fn empty_plan() -> FlashPlan {
    FlashPlan {
        container: String::new(),
        session: String::new(),
        expected_idents: Vec::new(),
        sa2: None,
        alfids: Alfids {
            erase: FormatId::default(),
            download: FormatId::default(),
            check: FormatId::default(),
            effective_version: SpecVersion::V2_0_0,
        },
        vw80126_version: SpecVersion::V2_0_0,
        layer_refs: Vec::new(),
        ident_descs: Vec::new(),
        steps: Vec::new(),
    }
}

#[test]
fn the_pre_and_post_programming_requests_come_out_of_the_data() {
    let Some(index) = open_index() else { return };

    let mut checked = 0usize;
    for platform in index.platforms.values() {
        let Some(bv) = platform.base_variants.get(ENGINE) else {
            continue;
        };
        let Some(Ok(services)) = bv.load_services() else {
            continue;
        };
        let plan = empty_plan();
        let seq = Sequence::new(&plan, &services);

        let Ok(off) = seq.control_dtc_setting(false) else {
            println!("SKIPPED: catalog has no ControlDTCSetting; re-run `just package-data`");
            return;
        };
        // 85 <type | suppress bit> <DTC group>. The type and the group come
        // from the database; bit 7 is set because these go out bus-wide.
        assert_eq!(off[0], 0x85);
        assert_eq!(
            off[1] & 0x80,
            0x80,
            "suppress-positive-response must be set"
        );
        assert_eq!(off[1] & 0x7F, 0x02, "Off");
        let on = seq.control_dtc_setting(true).expect("On encodes");
        assert_eq!(on[1] & 0x7F, 0x01, "On");
        assert_eq!(&on[2..], &off[2..], "only the type differs");

        // 28 <control type | suppress bit> <communication type>.
        let disable = seq.communication_control(false).expect("disable encodes");
        let enable = seq.communication_control(true).expect("enable encodes");
        assert_eq!(disable[0], 0x28);
        assert_ne!(
            disable[1], enable[1],
            "the two control types must not encode alike"
        );

        // The engine controller is emissions-related, so it carries mode $04,
        // functionally addressed.
        assert_eq!(
            seq.emission_dtc_clear(),
            Some((vec![0x04], true)),
            "the emissions clear comes from the catalog, not a constant"
        );

        assert_eq!(seq.ecu_reset().expect("ECUReset encodes"), vec![0x11, 0x01]);

        // 2E <did> <data>, both filled from the caller.
        assert_eq!(
            seq.write_data_by_identifier(0xF199, vec![0x26, 0x08, 0x1F])
                .expect("fingerprint write encodes"),
            vec![0x2E, 0xF1, 0x99, 0x26, 0x08, 0x1F]
        );
        checked += 1;
    }

    assert!(checked > 0, "no platform carries {ENGINE} with a catalog");
}
