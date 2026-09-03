//! Basic Settings (UDS RoutineControl, service 0x31) extraction.
//!
//! Basic Settings are not reached through a `diag_com_refs` service. Per ECU
//! variant the layer data carries, in its reference maps:
//!  * `dop_refs_map['DOP_TEXTTABLERoutiContrBasicSetti']` — a TEXTTABLE DOP
//!    whose compu scales map each routine name to its 16-bit RID;
//!  * `table_refs_map['TAB_RoutiContrBasicSetti']` — the request table; each
//!    row's `parameter.db_object_ref` is that routine's option-record struct;
//!  * `table_refs_map['TAB_RoutiStatuRecorRequeRoutiResulBasicSetti']` — the
//!    result table, same shape;
//!  * `request_refs_map['Req_RoutiContrStartBasicSetti']` — the Start request
//!    template, carrying any fixed `CODED-CONST` option-record prefix.
//!
//! See `mcd-db/FORMATS.md` §9.

use mcd_objects::Value;
use serde_json::{json, Value as J};

use crate::error::Result;
use crate::parse_dop::parse_dop;
use crate::project::Project;
use crate::table_refs::{map_entry, name_codes, table_key_to_struct};
use crate::traverse::{field, SectionFile, VariantJob};

/// Request-table names (the common one and the A/C-ECU variant).
const REQUEST_TABLES: &[&str] = &[
    "TAB_RoutiContrBasicSetti",
    "TAB_RoutiContrOptioRecorStartRoutiBasicSetti",
];
const RESULT_TABLES: &[&str] = &["TAB_RoutiStatuRecorRequeRoutiResulBasicSetti"];

/// Extract the Basic Settings routines of one variant — `None` when the
/// variant defines none.
pub fn extract_variant(
    project: &Project,
    layers: &[&Value],
    job: &VariantJob,
) -> Result<Option<SectionFile>> {
    let layer = &job.variant_layer;
    let Some(name_rid) = name_codes(project, layer, "DOP_TEXTTABLERoutiContrBasicSetti")? else {
        return Ok(None);
    };

    let (request_structs, request_table_name) =
        table_key_to_struct(project, layer, REQUEST_TABLES)?;
    let (result_structs, result_table_name) = table_key_to_struct(project, layer, RESULT_TABLES)?;
    // The file-level long name is the umbrella request table's own long name
    // (e.g. "Routine Control Option Records: Start Routine / Basic Setting"),
    // falling back to the result table's — often absent, hence `null`.
    let file_long_name = request_table_name.or(result_table_name);
    let (prefix, shift) = option_prefix(project, layers, layer)?;

    let mut routines = Vec::new();
    for (name, rid) in name_rid {
        let request = request_structs
            .get(&name)
            .map(|reference| structure_from_ref(project, layers, reference))
            .transpose()?;
        let request = prepend_prefix(request, &prefix, shift);
        let result = result_structs
            .get(&name)
            .map(|reference| structure_from_ref(project, layers, reference))
            .transpose()?;
        let long_name = result
            .as_ref()
            .and_then(structure_long_name)
            .or_else(|| request.as_ref().and_then(structure_long_name));
        routines.push(json!({
            "name": name,
            "rid": rid,
            "long_name": long_name,
            "request": request,
            "result": result,
        }));
    }

    Ok(Some(SectionFile {
        name: format!("BS_{}", job.variant_name),
        content: json!({
            "ev_short_name": job.variant_name,
            "long_name": file_long_name,
            "routines": routines,
        }),
    }))
}

/// Load a routine's `MCD_DB_PARAMETER_STRUCTURE` and normalize it via `parse_dop`.
fn structure_from_ref(project: &Project, layers: &[&Value], reference: &Value) -> Result<J> {
    let object = project.load_dop_without_pool_id(layers, reference)?;
    parse_dop(project, layers, &object)
}

fn structure_long_name(structure: &J) -> Option<String> {
    structure
        .get("long_name")
        .and_then(J::as_str)
        .map(str::to_string)
}

/// Extract the fixed option-record prefix from the `Req_RoutiContrStartBasic
/// Setti` request template: the `CODED-CONST` parameters declared strictly
/// between the RID (`eTABLE_KEY`) and the option record (`eTABLE_STRUCT`).
/// Returns the rebased prefix parameters and the byte shift the per-routine
/// structure must move by.
fn option_prefix(project: &Project, layers: &[&Value], layer: &Value) -> Result<(Vec<J>, i64)> {
    let Some(req_ref) = map_entry(layer, "request_refs_map", "Req_RoutiContrStartBasicSetti")
    else {
        return Ok((Vec::new(), 0));
    };
    let request = project.load_object_by_reference(req_ref)?;
    let params = match field(&request, "request_parameters").and_then(Value::as_list) {
        Some(p) => p,
        None => return Ok((Vec::new(), 0)),
    };
    let kind = |p: &Value| {
        field(p, "mcd_parameter_type")
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let key_idx = params
        .iter()
        .position(|p| kind(p).as_deref() == Some("eTABLE_KEY"));
    let struct_idx = params
        .iter()
        .position(|p| kind(p).as_deref() == Some("eTABLE_STRUCT"));
    let (Some(key_idx), Some(struct_idx)) = (key_idx, struct_idx) else {
        return Ok((Vec::new(), 0));
    };
    if struct_idx <= key_idx + 1 {
        return Ok((Vec::new(), 0)); // option record sits directly after the RID
    }

    let prefix_params = &params[key_idx + 1..struct_idx];
    let byte_pos = |p: &Value| {
        field(p, "byte_position")
            .and_then(Value::as_int)
            .unwrap_or(0)
    };
    // Prefix is rebased to 0; the per-routine struct shifts up by the prefix width.
    let option_start = prefix_params.iter().map(byte_pos).min().unwrap_or(0);
    let struct_bp = byte_pos(&params[struct_idx]);

    let mut prefix = Vec::new();
    for param in prefix_params {
        let mut parsed = parse_dop(project, layers, param)?;
        shift_byte_position(&mut parsed, -option_start);
        prefix.push(parsed);
    }
    Ok((prefix, struct_bp - option_start))
}

/// Move a parsed parameter's `byte_position` by `delta`, if it has one.
fn shift_byte_position(param: &mut J, delta: i64) {
    if let Some(bp) = param.get("byte_position").and_then(J::as_i64) {
        if let J::Object(m) = param {
            m.insert("byte_position".into(), J::from(bp + delta));
        }
    }
}

/// Prepend the EV-wide option prefix to one routine's option-record structure,
/// shifting that structure's parameters by `shift` bytes.
fn prepend_prefix(request: Option<J>, prefix: &[J], shift: i64) -> Option<J> {
    if prefix.is_empty() {
        return request;
    }
    match request {
        Some(mut structure) => {
            let obj = structure.as_object_mut()?;
            let mut params: Vec<J> = obj
                .get("parameters")
                .and_then(J::as_array)
                .cloned()
                .unwrap_or_default();
            params
                .iter_mut()
                .for_each(|p| shift_byte_position(p, shift));
            let mut combined = prefix.to_vec();
            combined.extend(params);
            obj.insert("parameters".into(), J::Array(combined));
            if let Some(bs) = obj.get("byte_size").and_then(J::as_i64) {
                obj.insert("byte_size".into(), J::from(bs + shift));
            }
            Some(structure)
        }
        None => Some(json!({
            "type": "STRUCTURE",
            "long_name": J::Null,
            "description": J::Null,
            "byte_size": shift,
            "parameters": prefix,
        })),
    }
}
