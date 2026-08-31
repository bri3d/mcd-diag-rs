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

pub(crate) fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_obj().and_then(|o| o.get(key))
}

pub(crate) fn req<'a>(v: &'a Value, key: &str) -> Result<&'a Value> {
    field(v, key).ok_or_else(|| perr(format!("missing field '{key}'")))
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
    /// This variant's own layer-data object.
    pub variant_layer: Value,
    /// This variant's `{pool_id, object_id}` reference (`None` for the base
    /// variant) — used to load the `MCD_DB_ECU_VARIANT` object.
    pub variant_reference: Option<Value>,
}

impl VariantJob {
    /// The layer-data resolution stack for PoolID-less DOP references:
    /// `[variant, base, ...protocol]`.
    pub(crate) fn layers(&self, protocol: &[Value]) -> Vec<Value> {
        let mut layers = Vec::with_capacity(2 + protocol.len());
        layers.push(self.variant_layer.clone());
        layers.push((*self.base_layer).clone());
        layers.extend(protocol.iter().cloned());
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
    let mut list = Vec::new();
    for parent in req(&uds, "parent_layers_vector")?.as_list().unwrap_or(&[]) {
        if let Some(pool_id) = parent.as_str() {
            list.push(project.load_object_by_id(pool_id, LAYER_DATA)?);
        }
    }
    list.push(uds);
    if let Ok(obd) = project.load_object_by_id("0.0.0@PR_OBDOnCAN.pr", LAYER_DATA) {
        list.push(obd);
    }
    Ok(list)
}

/// `(name, reference)` pairs of every ECU variant referenced by a base variant.
fn ecu_variant_map(db_project_data: &Value) -> Vec<(String, Value)> {
    let mut map = Vec::new();
    if let Some(coll) =
        field(db_project_data, "ecu_variant_ref_collection").and_then(Value::as_list)
    {
        for item in coll {
            let name = field(item, "name").and_then(Value::as_str);
            let reference = field(item, "reference");
            if let (Some(name), Some(reference)) = (name, reference) {
                map.push((name.to_string(), reference.clone()));
            }
        }
    }
    map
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
    // Newer projects (VW25X, VW416CSPA, VW53X …) keep each ECU variant in its
    // own `EV_*.ev` pool instead of inside the base variant's `.bv` pool. The
    // access key then names that pool rather than an object within this one,
    // and the variant's layer data is the pool's own `LAYER_DATA` object.
    let ev_pool_id = field(access_key, "pool_id")
        .and_then(Value::as_str)
        .unwrap_or(pool_id);
    project.load_object_by_id(ev_pool_id, LAYER_DATA)
}

/// Plan every variant job for one base variant pool — the base variant first,
/// then each ECU variant.
pub fn plan_base_variant(project: &Project, bv_pool_id: &str) -> Result<Vec<VariantJob>> {
    let project_data = project.load_object_by_id(bv_pool_id, PROJECT_DATA)?;
    let bv_name = field(req(&project_data, "ecu_base_variant_ref")?, "object_id")
        .and_then(Value::as_str)
        .ok_or_else(|| perr("project data has no ecu_base_variant_ref.object_id"))?
        .to_string();
    let base_layer = Arc::new(project.load_object_by_id(bv_pool_id, LAYER_DATA)?);

    let mut jobs = vec![VariantJob {
        bv_name: bv_name.clone(),
        bv_pool_id: bv_pool_id.to_string(),
        variant_name: bv_name.clone(),
        is_base: true,
        base_layer: Arc::clone(&base_layer),
        variant_layer: (*base_layer).clone(),
        variant_reference: None,
    }];
    for (variant_name, reference) in ecu_variant_map(&project_data) {
        let variant_layer = ecu_variant_layer_data(project, &reference)?;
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
