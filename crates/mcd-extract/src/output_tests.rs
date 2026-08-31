//! Output Tests (UDS Input/Output Control by Identifier, service `0x2F` —
//! "actuator tests") extraction.
//!
//! Like Basic Settings, Output Tests are not reached through a `diag_com_refs`
//! service. Per ECU variant the layer data carries, in its reference maps:
//!  * `dop_refs_map['DOP_TEXTTABLEInputOutpuIdentActuaTest']` — a TEXTTABLE
//!    DOP whose compu scales map each test name to its 16-bit IO-control DID;
//!  * `table_refs_map['TAB_IOContrActuaTest']` — the umbrella actuator-test
//!    table; each row's `parameter.db_object_ref` is that test's
//!    `STRUC_IOContrData*` control-data structure.
//!
//! `embeds_control_parameter` is read straight off the object graph. MCD
//! models the `0x2F` request two ways: either a standalone `controlParameter`
//! byte precedes the control-data structure, or the structure folds it in as
//! its first member. The embedded member is tagged `semantic:
//! 'CONTROLPARAMETER-ID'`, so a test embeds its control parameter exactly when
//! its control-data structure's first parameter carries that semantic — a
//! reliable signal that replaces the consumer's name-string heuristic.
//!
//! See `mcd-db/FORMATS.md` §9 (Basic Settings, the sibling section) and
//! `extract_output_tests.rs`.

use mcd_objects::Value;
use serde_json::{json, Value as J};

use crate::error::Result;
use crate::parse_dop::parse_dop;
use crate::project::Project;
use crate::table_refs::{map_entry, table_key_to_struct, texttable_name_codes};
use crate::traverse::{field, SectionFile, VariantJob};

/// TEXTTABLE DOP name in `dop_refs_map` (test name → 16-bit IO-control DID).
const TEXT_TABLE: &str = "DOP_TEXTTABLEInputOutpuIdentActuaTest";
/// Umbrella actuator-test table name in `table_refs_map`.
const CONTROL_TABLES: &[&str] = &["TAB_IOContrActuaTest"];

/// Extract the Output Tests of one variant — `None` when the variant defines
/// none.
pub fn extract_variant(
    project: &Project,
    protocol: &[Value],
    job: &VariantJob,
) -> Result<Option<SectionFile>> {
    let layer = &job.variant_layer;
    let Some(tt_ref) = map_entry(layer, "dop_refs_map", TEXT_TABLE) else {
        return Ok(None);
    };
    let text_table = project.load_object_by_reference(tt_ref)?;
    let mut name_did = texttable_name_codes(&text_table)?;
    name_did.sort_by_key(|(_, did)| *did);
    if name_did.is_empty() {
        return Ok(None);
    }

    let layers = job.layers(protocol);
    let (control_structs, table_long_name) = table_key_to_struct(project, layer, CONTROL_TABLES)?;

    let mut tests = Vec::new();
    for (name, did) in name_did {
        let mut control_data = J::Null;
        let mut long_name = J::Null;
        let mut embeds = false;
        if let Some(reference) = control_structs.get(&name) {
            // Load the raw structure first: `embeds_control_parameter` reads
            // the `semantic` field, which `parse_dop` does not preserve.
            let raw = project.load_dop_without_pool_id(&layers, reference)?;
            embeds = embeds_control_parameter(&raw);
            let parsed = parse_dop(project, &layers, &raw)?;
            long_name = parsed.get("long_name").cloned().unwrap_or(J::Null);
            control_data = parsed;
        }
        tests.push(json!({
            "name": name,
            "did": did,
            "long_name": long_name,
            "embeds_control_parameter": embeds,
            "control_data": control_data,
        }));
    }

    Ok(Some(SectionFile {
        name: format!("OT_{}", job.variant_name),
        content: json!({
            "ev_short_name": job.variant_name,
            "long_name": table_long_name,
            "tests": tests,
        }),
    }))
}

/// Whether a control-data structure embeds the UDS `controlParameter` byte as
/// its first member. MCD tags that member `semantic: 'CONTROLPARAMETER-ID'`;
/// when the `0x2F` request instead carries a standalone control parameter the
/// structure has no such member. Read off the raw `MCD_DB_PARAMETER_STRUCTURE`
/// — `parse_dop` does not preserve `semantic`.
fn embeds_control_parameter(raw_struct: &Value) -> bool {
    let Some(first) = field(raw_struct, "parameters")
        .and_then(Value::as_list)
        .and_then(<[Value]>::first)
    else {
        return false;
    };
    field(first, "byte_position").and_then(Value::as_int) == Some(0)
        && field(first, "semantic").and_then(Value::as_str) == Some("CONTROLPARAMETER-ID")
}
