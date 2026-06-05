//! Per-base-variant CAN addressing.
//!
//! UDS base variants carry an ISO-TP request/response id pair as
//! `MCD_DB_PROTOCOL_PARAMETER` objects in their layer data: `long_name`
//! `CP_CanPhysReqId` is the tester→ECU (tx) id, `CP_CanRespUSDTId` the
//! ECU→tester (rx) id. TP2.0 (KWP2000-on-CAN) base variants instead carry the
//! VW TP2.0 comparams (`CPM_VWTP_*`, matched by `short_name`): a logical
//! destination address plus the channel-setup ids.

use mcd_objects::Value;
use mcd_schema::{CanAddresses, Protocol, Tp20Addressing};

use crate::error::Result;
use crate::project::Project;
use crate::traverse::{field, perr, req, LAYER_DATA, PROJECT_DATA};

/// The CAN addressing of one base variant.
pub struct RoutingEntry {
    pub bv_name: String,
    pub addresses: CanAddresses,
}

/// Extract the CAN addressing for one base variant pool.
pub fn extract_routing(
    project: &Project,
    bv_pool_id: &str,
    protocol: Protocol,
) -> Result<RoutingEntry> {
    let project_data = project.load_object_by_id(bv_pool_id, PROJECT_DATA)?;
    let bv_name = field(req(&project_data, "ecu_base_variant_ref")?, "object_id")
        .and_then(Value::as_str)
        .ok_or_else(|| perr("project data has no ecu_base_variant_ref.object_id"))?
        .to_string();
    let layer = project.load_object_by_id(bv_pool_id, LAYER_DATA)?;

    let addresses = match protocol {
        Protocol::Uds => CanAddresses {
            tx: find_param(&layer, "long_name", "CP_CanPhysReqId").unwrap_or(0),
            rx: find_param(&layer, "long_name", "CP_CanRespUSDTId").unwrap_or(0),
            protocol: Protocol::Uds,
            tp20: None,
        },
        // The dynamic channel is driven by the destination address; the setup
        // request/response ids go in tx/rx for reference.
        Protocol::Kwp2000Tp20 => {
            let dest = find_param(&layer, "short_name", "CPM_VWTP_DestAddr").unwrap_or(0) as u8;
            let setup_id =
                find_param(&layer, "short_name", "CPM_VWTP_PhysReqIdSetup").unwrap_or(0x200);
            let ecu_tx_id =
                find_param(&layer, "short_name", "CPM_VWTP_PhysRespIdCon").unwrap_or(0x300);
            CanAddresses {
                tx: setup_id,
                rx: setup_id + u32::from(dest),
                protocol: Protocol::Kwp2000Tp20,
                tp20: Some(Tp20Addressing { dest, setup_id, ecu_tx_id }),
            }
        }
    };
    Ok(RoutingEntry { bv_name, addresses })
}

/// Depth-first search for an `MCD_DB_PROTOCOL_PARAMETER` whose `key` field
/// (`long_name` for UDS comparams, `short_name` for the `CPM_VWTP_*` ones)
/// equals `name`, returning its `default_mcd_value.value`.
fn find_param(value: &Value, key: &str, name: &str) -> Option<u32> {
    match value {
        Value::Obj(obj) => {
            if obj.get(key).and_then(Value::as_str) == Some(name) {
                if let Some(v) = obj
                    .get("default_mcd_value")
                    .and_then(Value::as_obj)
                    .and_then(|m| m.get("value"))
                    .and_then(Value::as_int)
                {
                    return Some(v as u32);
                }
            }
            obj.iter().find_map(|(_, child)| find_param(child, key, name))
        }
        Value::List(list) => list.iter().find_map(|child| find_param(child, key, name)),
        _ => None,
    }
}
