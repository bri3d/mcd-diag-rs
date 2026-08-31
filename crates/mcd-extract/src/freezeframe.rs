//! Freeze Frame (DTC extended data, UDS 0x19/0x06) extraction — the
//! `MUX_DTCExtenDataRecor` multiplexer's cases.
//!
//! ## Where the MUX comes from
//!
//! Most ECUs never declare one. `PR_UDSOnCAN` carries a generic
//! `MUX_DTCExtenDataRecor` (records `0x01` Standard DTC Information, `0x02`
//! Standard Freeze Frame#1, `0x71` Standard Freeze Frame Dynamic) that every
//! UDS layer inherits, and a base variant or ECU variant overrides it only to
//! add its own records — `0x70` "Standard Freeze Frame ECM", the OBD
//! `0x91`–`0x93` group, and so on.
//!
//! So the MUX is resolved differently per job kind:
//!
//! * **Base variant** — up the whole inheritance stack (`[base, ...protocol]`),
//!   so a BV that declares no MUX of its own still gets the inherited one.
//! * **ECU variant** — from its own layer only. An EV that inherits its MUX
//!   gets no file, and `mcd-db`'s `BaseVariantIndex::load_freezeframe` falls
//!   back to the base variant's at runtime. Emitting the inherited MUX per EV
//!   instead would be byte-identical output repeated once per variant — 858
//!   times over for VW37X `BV_EnginContrModul1UDS`, whose freeze-frame JSON is
//!   ~7 MB apiece.

use mcd_objects::Value;
use serde_json::{json, Value as J};

use crate::error::Result;
use crate::parse_dop::{parse_dop, to_json};
use crate::project::Project;
use crate::table_refs::map_entry;
use crate::traverse::{field, perr, req, SectionFile, VariantJob};

/// Extract the Freeze Frame definitions of one variant — `None` if neither it
/// nor (for a base variant) anything it inherits from declares a
/// `MUX_DTCExtenDataRecor` multiplexer.
pub fn extract_variant(
    project: &Project,
    protocol: &[Value],
    job: &VariantJob,
) -> Result<Option<SectionFile>> {
    let layers = job.layers(protocol);
    // `layers` already starts with the variant's own layer, so the base-variant
    // search finds an own MUX before an inherited one.
    let search: &[Value] = if job.is_base {
        &layers
    } else {
        std::slice::from_ref(&job.variant_layer)
    };
    let Some(mux_ref) = search
        .iter()
        .find_map(|layer| map_entry(layer, "dop_refs_map", "MUX_DTCExtenDataRecor"))
    else {
        return Ok(None);
    };

    let mux = project.load_dop_without_pool_id(&layers, mux_ref)?;
    if field(&mux, "#OBJECT_TYPE").and_then(Value::as_str) != Some("MCD_DB_PARAMETER_MULTIPLEXER") {
        return Err(perr("Freeze Frame DOP is not a MUX"));
    }
    let switch_key = req(&mux, "switch_key")?;
    if field(switch_key, "bit_position").and_then(Value::as_int) != Some(0)
        || field(switch_key, "byte_position").and_then(Value::as_int) != Some(0)
    {
        return Err(perr("Freeze Frame MUX switch key is not at byte 0 bit 0"));
    }
    let switch_dop = project.load_object_by_reference(req(switch_key, "dop_base_ref")?)?;
    if req(req(&switch_dop, "diag_coded_type")?, "bit_length")?.as_int() != Some(8) {
        return Err(perr("Freeze Frame MUX switch key is not 8 bits"));
    }

    let data_offset = to_json(req(&mux, "byte_position")?);

    let mut records = Vec::new();
    for case in req(&mux, "cases")?.as_list().unwrap_or(&[]) {
        let lower = req(case, "lower_limit")?;
        let upper = req(case, "upper_limit")?;
        if field(lower, "limit_type").and_then(Value::as_str) != Some("eLIMIT_CLOSED")
            || field(upper, "limit_type").and_then(Value::as_str) != Some("eLIMIT_CLOSED")
        {
            return Err(perr("Freeze Frame case limits are not CLOSED"));
        }
        let structure =
            project.load_dop_without_pool_id(&layers, req(case, "structure_dop_ref")?)?;
        let parsed = parse_dop(project, &layers, &structure)?;
        if parsed.get("type").and_then(J::as_str) != Some("STRUCTURE") {
            return Err(perr("Freeze Frame case structure is not a STRUCTURE"));
        }
        records.push(json!({
            "name": to_json(req(case, "long_name")?),
            "description": to_json(req(case, "description")?),
            "lower_limit": limit_value(req(lower, "mcd_value")?)?,
            "upper_limit": limit_value(req(upper, "mcd_value")?)?,
            "data_offset": data_offset,
            "obj": parsed,
        }));
    }
    Ok(Some(SectionFile {
        name: format!("FF_{}", job.variant_name),
        content: J::Array(records),
    }))
}

/// A case limit value: parsed as an integer when possible, else kept as the
/// raw string.
fn limit_value(mcd_value: &Value) -> Result<J> {
    let value = req(mcd_value, "value")?;
    match value.as_str() {
        Some(s) => match s.trim().parse::<i64>() {
            Ok(n) => Ok(J::from(n)),
            Err(_) => Ok(J::String(s.to_string())),
        },
        None => Ok(to_json(value)),
    }
}
