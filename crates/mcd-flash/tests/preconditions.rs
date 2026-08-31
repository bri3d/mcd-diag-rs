//! The pre-programming steps, against a real catalog.
//!
//! `checkProgrammingPreconditions` decoding — the retry that sends OBD-II mode
//! `$04` turns on the ECU naming exactly one precondition, so the list has to
//! decode to one identifiable entry — and the bus-quieting requests the
//! sequence builds around it. Reads `$MCD_ROOT`, else
//! `dist/MCD_Data_Output[.zip]`, and skips when there is none.

use std::path::Path;

use mcd_db::index::McdIndex;
use mcd_flash::{
    Alfids, FlashPlan, FormatId, Sequence, ServiceCatalog, SpecVersion, READINESS_CODE_NOT_RESET,
};

/// A base variant whose protocol layer declares the generic precondition
/// routine — every UDS engine controller does.
const ENGINE: &str = "BV_EnginContrModul1UDS";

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

/// The coded value of one precondition, read out of the routine's own
/// response DOP rather than assumed.
fn code_for(services: &mcd_schema::ServicesFile, name: &str) -> Option<u8> {
    let service = services
        .services
        .iter()
        .find(|s| s.short_name.contains("CheckProgrPreco"))?;
    let list = service
        .pos_response
        .as_ref()?
        .parameters
        .iter()
        .find(|p| p.short_name.as_deref() == Some("Param_ProgrPrecoList"))?;
    let mcd_schema::Dop::EndOfPdu { structure, .. } = list.dop.as_ref()? else {
        return None;
    };
    let mcd_schema::Dop::Leaf(leaf) = structure.parameters.first()?.dop.as_ref()? else {
        return None;
    };
    leaf.compu_scales
        .iter()
        .find(|s| s.long_name.as_deref() == Some(name))?
        .lower_limit
        .as_u64()
        .map(|v| v as u8)
}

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
        let Some(code) = code_for(&services, READINESS_CODE_NOT_RESET) else {
            println!(
                "SKIPPED: this data set has no precondition response DOP — it predates \
                 `pos_response` extraction; re-run `just package-data`"
            );
            return;
        };

        let seq = ServiceCatalog::new(&services);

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
            println!(
                "SKIPPED: this data set carries no ControlDTCSetting — it predates the \
                 pre-programming service extraction; re-run `just package-data`"
            );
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
