//! Shared project-traversal helpers and the per-variant job planner.
//!
//! Extraction is parallelized at the granularity of one ECU variant: a base
//! variant with hundreds of variants (e.g. the engine ECU) becomes hundreds of
//! independent [`VariantJob`]s rather than one indivisible task.

use std::sync::Arc;

use mcd_objects::Value;

use crate::error::{ExtractError, Result};
use crate::project::Project;

pub(crate) const LAYER_DATA: &str = "#RtGen_DB_LAYER_DATA";
pub(crate) const PROJECT_DATA: &str = "#RtGen_DB_PROJECT_DATA";

pub(crate) fn perr(msg: impl Into<String>) -> ExtractError {
    ExtractError::parse(msg.into())
}

/// Optional field of an object value.
pub(crate) fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_obj().and_then(|o| o.get(key))
}

/// Required field of an object value.
pub(crate) fn req<'a>(v: &'a Value, key: &str) -> Result<&'a Value> {
    field(v, key).ok_or_else(|| perr(format!("missing field '{key}'")))
}

/// A list-valued field, empty when absent or not a list.
pub(crate) fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    field(v, key).and_then(Value::as_list).unwrap_or(&[])
}

/// Depth-first search for an object whose `key` field equals `name`,
/// returning its `default_mcd_value.value` — how comparams
/// (`MCD_DB_PROTOCOL_PARAMETER`) are read out of a layer.
pub(crate) fn find_default_value<'a, T>(
    v: &'a Value,
    key: &str,
    name: &str,
    coerce: fn(&'a Value) -> Option<T>,
) -> Option<T> {
    match v {
        Value::Obj(obj) => {
            // A match whose value is the wrong shape does not end the search.
            if obj.get(key).and_then(Value::as_str) == Some(name) {
                if let Some(value) = obj
                    .get("default_mcd_value")
                    .and_then(|m| field(m, "value"))
                    .and_then(coerce)
                {
                    return Some(value);
                }
            }
            obj.iter()
                .find_map(|(_, child)| find_default_value(child, key, name, coerce))
        }
        Value::List(items) => items
            .iter()
            .find_map(|child| find_default_value(child, key, name, coerce)),
        _ => None,
    }
}

/// The base variant's name from a pool's `PROJECT_DATA` object.
pub(crate) fn base_variant_name(project_data: &Value) -> Result<String> {
    field(req(project_data, "ecu_base_variant_ref")?, "object_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| perr("project data has no ecu_base_variant_ref.object_id"))
}

/// One output file: a name stem (no extension) and its JSON content.
pub struct SectionFile {
    pub name: String,
    pub content: serde_json::Value,
}

/// One extraction job — a single ECU variant (or the base variant itself) of
/// one base variant pool. Carries everything a section extractor needs.
pub struct VariantJob {
    /// Base variant name (the output subfolder).
    pub bv_name: String,
    /// Pool id of the base variant (`0.0.0@BV_*.bv`).
    pub bv_pool_id: String,
    /// ECU variant name (or the base variant name).
    pub variant_name: String,
    /// Whether this job is the base variant itself.
    pub is_base: bool,
    /// The base variant's layer-data object, shared across the BV's jobs.
    pub base_layer: Arc<Value>,
    /// This variant's own layer-data object (the base layer for a base job).
    pub variant_layer: Arc<Value>,
    /// This variant's `{pool_id, object_id}` reference (`None` for the base
    /// variant) — used to load the `MCD_DB_ECU_VARIANT` object.
    pub variant_reference: Option<Value>,
}

impl VariantJob {
    /// The layer-data resolution stack for PoolID-less DOP references:
    /// `[variant, base, ...protocol]`.
    pub fn layers<'a>(&'a self, protocol: &'a [Value]) -> Vec<&'a Value> {
        let mut layers = Vec::with_capacity(2 + protocol.len());
        layers.push(&*self.variant_layer);
        layers.push(&*self.base_layer);
        layers.extend(protocol.iter());
        layers
    }
}

/// Load the UDS protocol layer-data objects, in order of decreasing relevance.
///
/// KWP/TP2.0 base variants are transport stubs needing no protocol layer data,
/// so a legacy platform without `PR_UDSOnCAN.pr` gets an empty stack — it has
/// no UDS section jobs to resolve anyway.
pub fn protocol_layer_data(project: &Project) -> Result<Vec<Value>> {
    let Ok(uds) = project.load_object_by_id("0.0.0@PR_UDSOnCAN.pr", LAYER_DATA) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for parent in req(&uds, "parent_layers_vector")?.as_list().unwrap_or(&[]) {
        if let Some(pool_id) = parent.as_str() {
            out.push(project.load_object_by_id(pool_id, LAYER_DATA)?);
        }
    }
    out.push(uds);
    if let Ok(obd) = project.load_object_by_id("0.0.0@PR_OBDOnCAN.pr", LAYER_DATA) {
        out.push(obd);
    }
    Ok(out)
}

/// `(name, reference)` pairs of every ECU variant referenced by a base variant.
fn ecu_variant_map(db_project_data: &Value) -> Vec<(String, Value)> {
    list(db_project_data, "ecu_variant_ref_collection")
        .iter()
        .filter_map(|item| {
            let name = field(item, "name").and_then(Value::as_str)?;
            let reference = field(item, "reference")?;
            Some((name.to_string(), reference.clone()))
        })
        .collect()
}

/// Load an ECU variant's own layer-data object.
fn ecu_variant_layer_data(project: &Project, ev_reference: &Value) -> Result<Value> {
    let pool_id = field(ev_reference, "pool_id")
        .and_then(Value::as_str)
        .ok_or_else(|| perr("ECU variant reference has no pool_id"))?;
    let ev = project.load_object_by_reference(ev_reference)?;
    let location_refs = req(req(&ev, "ecu")?, "location_refs")?
        .as_list()
        .ok_or_else(|| perr("ecu.location_refs is not a list"))?;
    let first = location_refs
        .first()
        .ok_or_else(|| perr("ecu.location_refs is empty"))?;
    let access_key = req(req(first, "reference")?, "access_key")?;
    if let Some(layer_data_object_id) =
        field(access_key, "layer_data_object_id").and_then(Value::as_str)
    {
        return project.load_object_by_id(pool_id, layer_data_object_id);
    }
    // Some projects put each EV in its own `EV_*.ev` pool; then the access
    // key names that pool and its LAYER_DATA is the variant's.
    let ev_pool_id = field(access_key, "pool_id")
        .and_then(Value::as_str)
        .unwrap_or(pool_id);
    project.load_object_by_id(ev_pool_id, LAYER_DATA)
}

/// Plan every variant job for one base variant pool — the base variant first,
/// then each ECU variant.
pub fn plan_base_variant(project: &Project, bv_pool_id: &str) -> Result<Vec<VariantJob>> {
    let project_data = project.load_object_by_id(bv_pool_id, PROJECT_DATA)?;
    let bv_name = base_variant_name(&project_data)?;
    let base_layer = Arc::new(project.load_object_by_id(bv_pool_id, LAYER_DATA)?);

    let mut jobs = vec![VariantJob {
        bv_name: bv_name.clone(),
        bv_pool_id: bv_pool_id.to_string(),
        variant_name: bv_name.clone(),
        is_base: true,
        base_layer: Arc::clone(&base_layer),
        variant_layer: Arc::clone(&base_layer),
        variant_reference: None,
    }];
    for (variant_name, reference) in ecu_variant_map(&project_data) {
        let variant_layer = Arc::new(ecu_variant_layer_data(project, &reference)?);
        jobs.push(VariantJob {
            bv_name: bv_name.clone(),
            bv_pool_id: bv_pool_id.to_string(),
            variant_name,
            is_base: false,
            base_layer: Arc::clone(&base_layer),
            variant_layer,
            variant_reference: Some(reference),
        });
    }
    Ok(jobs)
}
