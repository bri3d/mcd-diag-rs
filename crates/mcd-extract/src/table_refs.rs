//! Shared layer-data reference-map lookups for the two refs-map table
//! sections — Basic Settings (RoutineControl `0x31`) and Output Tests
//! (IOControl `0x2F`).
//!
//! Unlike MWB / Adaptations / Coding (`table_service.rs`), neither section is
//! reached through a `diag_com_refs` service. Each is anchored, per ECU
//! variant, by a TEXTTABLE DOP mapping each entry name to its 16-bit id, plus
//! an umbrella `MCD_DB_TABLE` whose rows map each name to its option-record /
//! control-data structure — all resolved out of the EV layer data's
//! `dop_refs_map` / `table_refs_map`.

use std::collections::HashMap;

use mcd_objects::Value;

use crate::error::Result;
use crate::project::Project;
use crate::traverse::{field, perr, req};

/// Find a `{map_key, reference}` entry's reference in one of the layer-data
/// reference maps (`dop_refs_map`, `table_refs_map`, `request_refs_map`).
pub(crate) fn map_entry<'a>(layer: &'a Value, map_name: &str, key: &str) -> Option<&'a Value> {
    field(layer, map_name)?.as_list()?.iter().find_map(|entry| {
        if field(entry, "map_key").and_then(Value::as_str) == Some(key) {
            field(entry, "reference")
        } else {
            None
        }
    })
}

/// The sorted `(name, code)` pairs of the TEXTTABLE DOP `dop_name` names in
/// the layer's `dop_refs_map`; `None` when the layer has no such DOP or it
/// is empty.
pub(crate) fn name_codes(
    project: &Project,
    layer: &Value,
    dop_name: &str,
) -> Result<Option<Vec<(String, i64)>>> {
    let Some(tt_ref) = map_entry(layer, "dop_refs_map", dop_name) else {
        return Ok(None);
    };
    let text_table = project.load_object_by_reference(tt_ref)?;
    let mut pairs = texttable_name_codes(&text_table)?;
    pairs.sort_by_key(|(_, code)| *code);
    Ok((!pairs.is_empty()).then_some(pairs))
}

/// `(name, 16-bit code)` pairs from a `DOP_*_DOP_TEXTTABLE*` object — each
/// compu scale's `compu_const.value` (the entry name) and
/// `compu_const_as_coded_value.value` (the code: a Basic Settings RID or an
/// Output Test IO-control DID).
pub(crate) fn texttable_name_codes(text_table: &Value) -> Result<Vec<(String, i64)>> {
    let scales = field(text_table, "compu_method")
        .and_then(|m| field(m, "compu_internal_to_phys"))
        .and_then(|m| field(m, "compu_scales"))
        .and_then(Value::as_list)
        .ok_or_else(|| perr("TEXTTABLE DOP has no compu scales"))?;
    let mut out = Vec::new();
    for scale in scales {
        let name = field(scale, "compu_const")
            .and_then(|c| field(c, "value"))
            .and_then(Value::as_str);
        let code = field(scale, "compu_const_as_coded_value")
            .and_then(|c| field(c, "value"))
            .and_then(Value::as_int);
        if let (Some(name), Some(code)) = (name, code) {
            out.push((name.to_string(), code));
        }
    }
    Ok(out)
}

/// Walk an umbrella `MCD_DB_TABLE`'s rows, mapping each row `key` to its
/// option-record / control-data structure's `db_object_ref`. Also returns the
/// table's own `long_name` (used as the section file's long name).
/// `table_keys` lists the candidate `table_refs_map` keys (the common name
/// first, then any A/C-ECU variant).
pub(crate) fn table_key_to_struct(
    project: &Project,
    layer: &Value,
    table_keys: &[&str],
) -> Result<(HashMap<String, Value>, Option<String>)> {
    let mut out = HashMap::new();
    let table_ref = table_keys
        .iter()
        .find_map(|k| map_entry(layer, "table_refs_map", k));
    let Some(table_ref) = table_ref else {
        return Ok((out, None));
    };
    let table = project.load_object_by_reference(table_ref)?;
    let table_long_name = field(&table, "long_name")
        .and_then(Value::as_str)
        .map(str::to_string);

    for entry in req(&table, "table_key_map")?.as_list().unwrap_or(&[]) {
        let row = project.load_object_by_reference(req(entry, "reference")?)?;
        let parameter = req(&row, "parameter")?;
        let key = field(&row, "key")
            .and_then(Value::as_str)
            .or_else(|| field(parameter, "long_name").and_then(Value::as_str));
        let db_object_ref = field(parameter, "db_object_ref");
        if let (Some(key), Some(reference)) = (key, db_object_ref) {
            if !reference.is_null() {
                out.insert(key.to_string(), reference.clone());
            }
        }
    }
    Ok((out, table_long_name))
}
