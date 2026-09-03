//! Freeze Frame (UDS 0x19/0x06) extraction — the `MUX_DTCExtenDataRecor` cases.
//!
//! The MUX is normally inherited from `PR_UDSOnCAN`; a BV/EV overrides it only
//! to add records. Resolution differs by job: a base variant searches the whole
//! `[base, ...protocol]` stack; an ECU variant its own layer only (an EV with no
//! own MUX gets no file and `mcd-db` falls back to the BV's at runtime — emitting
//! the inherited MUX per EV would repeat multi-MB files hundreds of times).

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
    layers: &[&Value],
    job: &VariantJob,
) -> Result<Option<SectionFile>> {
    // `layers` already starts with the variant's own layer, so the base-variant
    // search finds an own MUX before an inherited one.
    let own = [&*job.variant_layer];
    let search: &[&Value] = if job.is_base { layers } else { &own };
    let Some(mux_ref) = search
        .iter()
        .find_map(|layer| map_entry(layer, "dop_refs_map", "MUX_DTCExtenDataRecor"))
    else {
        return Ok(None);
    };

    let mux = project.load_dop_without_pool_id(layers, mux_ref)?;
    if field(&mux, "#OBJECT_TYPE").and_then(Value::as_str) != Some("MCD_DB_PARAMETER_MULTIPLEXER") {
        return Err(perr("Freeze Frame DOP is not a MUX"));
    }
    let switch_key = req(&mux, "switch_key")?;
    // The runtime decoder assumes a 1-byte record id at offset 0.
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
            project.load_dop_without_pool_id(layers, req(case, "structure_dop_ref")?)?;
        let parsed = parse_dop(project, layers, &structure)?;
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
