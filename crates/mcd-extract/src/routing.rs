//! CAN routing extraction — the per-base-variant request/response CAN IDs.
//!
//! The IDs live as `MCD_DB_PROTOCOL_PARAMETER` objects nested in the base
//! variant's layer data: `long_name` `CP_CanPhysReqId` carries the tester→ECU
//! (tx) id, `CP_CanRespUSDTId` the ECU→tester (rx) id, each in
//! `default_mcd_value.value`.

use mcd_objects::Value;

use crate::error::Result;
use crate::project::Project;
use crate::traverse::{field, perr, req, LAYER_DATA, PROJECT_DATA};

/// The CAN addresses of one base variant.
pub struct RoutingEntry {
    pub bv_name: String,
    pub tx: Option<u32>,
    pub rx: Option<u32>,
}

/// Extract the CAN addresses for one base variant pool.
pub fn extract_routing(project: &Project, bv_pool_id: &str) -> Result<RoutingEntry> {
    let project_data = project.load_object_by_id(bv_pool_id, PROJECT_DATA)?;
    let bv_name = field(req(&project_data, "ecu_base_variant_ref")?, "object_id")
        .and_then(Value::as_str)
        .ok_or_else(|| perr("project data has no ecu_base_variant_ref.object_id"))?
        .to_string();
    let layer = project.load_object_by_id(bv_pool_id, LAYER_DATA)?;
    Ok(RoutingEntry {
        bv_name,
        tx: find_can_param(&layer, "CP_CanPhysReqId"),
        rx: find_can_param(&layer, "CP_CanRespUSDTId"),
    })
}

/// Depth-first search for the protocol parameter named `cp_name`, returning its
/// `default_mcd_value.value`.
fn find_can_param(value: &Value, cp_name: &str) -> Option<u32> {
    match value {
        Value::Obj(obj) => {
            if obj.get("long_name").and_then(Value::as_str) == Some(cp_name) {
                return obj
                    .get("default_mcd_value")
                    .and_then(Value::as_obj)
                    .and_then(|m| m.get("value"))
                    .and_then(Value::as_int)
                    .map(|n| n as u32);
            }
            obj.iter().find_map(|(_, child)| find_can_param(child, cp_name))
        }
        Value::List(list) => list.iter().find_map(|child| find_can_param(child, cp_name)),
        _ => None,
    }
}
