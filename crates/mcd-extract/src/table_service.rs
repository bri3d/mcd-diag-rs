//! Generic table-key / table-struct extraction — the shared shape behind MWB
//! (UDS 0x22), Adaptations and Coding (UDS 0x2E), which differ only in the
//! service name, whether the request or the positive response carries the
//! table, and a couple of position/lookup quirks.

use std::collections::HashMap;

use mcd_objects::Value;
use serde_json::{json, Value as J};

use crate::error::Result;
use crate::parse_dop::parse_dop;
use crate::project::Project;
use crate::traverse::{field, perr, req, SectionFile, VariantJob};

/// Configuration distinguishing the three table services.
#[derive(Clone, Copy)]
pub struct TableSection {
    /// `diag_com_refs` key naming the diagnostic service.
    pub service_name: &'static str,
    /// Output file-name prefix (`MWB` / `ADP` / `VRC`).
    pub file_prefix: &'static str,
    /// `true`: the table is in the service request; `false`: the positive response.
    pub use_request: bool,
    /// Whether to assert the table-struct parameter sits at byte 3.
    pub check_struct_position: bool,
    /// Whether to retry the table-row lookup with `_`→` ` (the MWB BCM quirk).
    pub key_underscore_fallback: bool,
}

pub const MWB: TableSection = TableSection {
    service_name: "DiagnServi_ReadDataByIdentMeasuValue",
    file_prefix: "MWB",
    use_request: false,
    check_struct_position: true,
    key_underscore_fallback: true,
};

pub const ADAPTATIONS: TableSection = TableSection {
    service_name: "DiagnServi_WriteDataByIdentCalibData",
    file_prefix: "ADP",
    use_request: true,
    check_struct_position: false,
    key_underscore_fallback: false,
};

pub const CODING: TableSection = TableSection {
    service_name: "DiagnServi_WriteDataByIdentVariaCodinTextu",
    file_prefix: "VRC",
    use_request: true,
    check_struct_position: true,
    key_underscore_fallback: false,
};

/// Extract one table section for a single variant — `None` if the variant
/// has no such service.
pub fn extract_variant(
    project: &Project,
    layers: &[&Value],
    job: &VariantJob,
    section: TableSection,
) -> Result<Option<SectionFile>> {
    match keys_and_table(project, layers, &job.variant_layer, section)? {
        None => Ok(None),
        Some(table) => Ok(Some(SectionFile {
            name: format!("{}_{}", section.file_prefix, job.variant_name),
            content: J::Array(build_dids(&table, section)?),
        })),
    }
}

struct Table {
    keys: Vec<(i64, J, J)>,
    rows: HashMap<String, J>,
}

fn keys_and_table(
    project: &Project,
    layers: &[&Value],
    layer_data: &Value,
    section: TableSection,
) -> Result<Option<Table>> {
    let diag_com_refs = req(layer_data, "diag_com_refs")?.as_list().unwrap_or(&[]);
    let entry = diag_com_refs
        .iter()
        .find(|e| field(e, "map_key").and_then(Value::as_str) == Some(section.service_name));
    let Some(entry) = entry else { return Ok(None) };

    let service =
        project.load_object_by_reference(req(req(entry, "reference")?, "attrib_obj_ref")?)?;
    let diag_com = req(req(&service, "data_primitive")?, "diag_com_primitive")?;

    // The table parameters live in the request, or in the single positive response.
    let container = if section.use_request {
        project.load_object_by_reference(req(diag_com, "request_ref")?)?
    } else {
        let positive = req(diag_com, "positive_response_ref_collection")?
            .as_list()
            .ok_or_else(|| perr("positive_response_ref_collection is not a list"))?;
        if positive.len() != 1 {
            return Err(perr("service has multiple positive responses"));
        }
        project.load_object_by_reference(req(&positive[0], "reference")?)?
    };
    let params_key = if section.use_request {
        "request_parameters"
    } else {
        "response_parameters"
    };

    let mut table_key = None;
    let mut table_struct = None;
    for param in req(&container, params_key)?.as_list().unwrap_or(&[]) {
        match field(param, "#OBJECT_TYPE").and_then(Value::as_str) {
            Some("MCD_DB_PARAMETER_TABLE_KEY") => table_key = Some(param),
            Some("MCD_DB_PARAMETER_TABLESTRUCT") => table_struct = Some(param),
            _ => {}
        }
    }
    let table_key = table_key.ok_or_else(|| perr("no table key parameter"))?;
    let table_struct = table_struct.ok_or_else(|| perr("no table struct parameter"))?;

    // SID at byte 0, DID at 1–2, record data from 3.
    check_position(table_key, 1, "table key")?;
    if section.check_struct_position {
        check_position(table_struct, 3, "table struct")?;
    }

    let parsed_keys = parse_dop(project, layers, table_key)?;
    let parsed_struct = parse_dop(project, layers, table_struct)?;

    let mut keys = Vec::new();
    for k in parsed_keys
        .get("keys")
        .and_then(J::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        let did = k
            .get("key_value")
            .and_then(J::as_i64)
            .ok_or_else(|| perr("key has no DID"))?;
        keys.push((
            did,
            k.get("long_name").cloned().unwrap_or(J::Null),
            k.get("long_name_id").cloned().unwrap_or(J::Null),
        ));
    }
    let mut rows = HashMap::new();
    for row in parsed_struct
        .get("table_rows")
        .and_then(J::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        if let Some(name) = row.get("long_name").and_then(J::as_str) {
            rows.insert(name.to_string(), row.clone());
        }
    }
    Ok(Some(Table { keys, rows }))
}

fn check_position(param: &Value, expected_byte: i64, ctx: &str) -> Result<()> {
    let byte = field(param, "byte_position").and_then(Value::as_int);
    let bit = field(param, "bit_position").and_then(Value::as_int);
    if byte != Some(expected_byte) || bit != Some(0) {
        return Err(perr(format!(
            "{ctx}: expected byte {expected_byte} bit 0, got {byte:?}/{bit:?}"
        )));
    }
    Ok(())
}

fn build_dids(table: &Table, section: TableSection) -> Result<Vec<J>> {
    let mut list = Vec::new();
    for (did, long_name, long_name_id) in &table.keys {
        let row = long_name
            .as_str()
            .and_then(|name| {
                table.rows.get(name).or_else(|| {
                    section
                        .key_underscore_fallback
                        .then(|| table.rows.get(&name.replace('_', " ")))
                        .flatten()
                })
            })
            .ok_or_else(|| perr(format!("failed to find table row for DID {did}")))?;

        if row.get("default_value").is_some_and(|v| !v.is_null()) {
            return Err(perr("table row parameter has a default"));
        }
        if row.get("parameter_type").and_then(J::as_str) != Some("VALUE") {
            return Err(perr("table row parameter is not VALUE"));
        }
        let structure = row.get("dop").cloned().unwrap_or(J::Null);
        if structure.get("type").and_then(J::as_str) != Some("STRUCTURE") {
            return Err(perr("table row structure is not a STRUCTURE"));
        }
        list.push(json!({
            "did": did,
            "long_name": long_name,
            "long_name_id": long_name_id,
            "description": row.get("description").cloned().unwrap_or(J::Null),
            "byte_position": row.get("byte_position").cloned().unwrap_or(J::Null),
            "bit_position": row.get("bit_position").cloned().unwrap_or(J::Null),
            "structure": structure,
        }));
    }
    Ok(list)
}
