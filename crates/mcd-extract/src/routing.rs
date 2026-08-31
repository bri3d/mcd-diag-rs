//! Per-base-variant CAN addressing.
//!
//! UDS base variants carry an ISO-TP request/response id pair as
//! `MCD_DB_PROTOCOL_PARAMETER` objects in their layer data: `long_name`
//! `CP_CanPhysReqId` is the tester→ECU (tx) id, `CP_CanRespUSDTId` the
//! ECU→tester (rx) id. TP2.0 (KWP2000-on-CAN) base variants instead carry the
//! VW TP2.0 comparams (`CPM_VWTP_*`, matched by `short_name`): a logical
//! destination address plus the channel-setup ids.

use std::collections::BTreeMap;

use mcd_objects::Value;
use mcd_schema::{CanAddresses, DoIpAddressing, LogicalLink, Protocol, Tp20Addressing};

use crate::error::Result;
use crate::project::Project;
use crate::translations::Translations;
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
    doip_tester: Option<u16>,
) -> Result<RoutingEntry> {
    let project_data = project.load_object_by_id(bv_pool_id, PROJECT_DATA)?;
    let bv_name = field(req(&project_data, "ecu_base_variant_ref")?, "object_id")
        .and_then(Value::as_str)
        .ok_or_else(|| perr("project data has no ecu_base_variant_ref.object_id"))?
        .to_string();
    let layer = project.load_object_by_id(bv_pool_id, LAYER_DATA)?;

    // DoIP is an alternative transport for the same UDS base variant, so it is
    // read alongside the CAN ids rather than instead of them.
    let doip = doip_tester
        .zip(find_param(&layer, "short_name", "CP_DoIPLogicalEcuAddress"))
        .map(|(tester_address, ecu)| DoIpAddressing {
            ecu_address: ecu as u16,
            tester_address,
        });

    // Target for functionally addressed services (OBD mode 04 and friends).
    let func_tx = find_param_inherited(project, &layer, "short_name", "CP_CanFuncReqId", 4);

    let addresses = match protocol {
        Protocol::Uds => CanAddresses {
            tx: find_param(&layer, "long_name", "CP_CanPhysReqId").unwrap_or(0),
            rx: find_param(&layer, "long_name", "CP_CanRespUSDTId").unwrap_or(0),
            protocol: Protocol::Uds,
            tp20: None,
            doip,
            func_tx,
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
                tp20: Some(Tp20Addressing {
                    dest,
                    setup_id,
                    ecu_tx_id,
                }),
                doip,
                func_tx,
            }
        }
    };
    Ok(RoutingEntry { bv_name, addresses })
}

/// Resolve a comparam through the layer's parent stack; `CP_CanFuncReqId`
/// lives on the protocol layer, not the base variant.
fn find_param_inherited(
    project: &Project,
    layer: &Value,
    key: &str,
    name: &str,
    depth: u8,
) -> Option<u32> {
    if let Some(v) = find_param(layer, key, name) {
        return Some(v);
    }
    if depth == 0 {
        return None;
    }
    let parents = field(layer, "parent_layers_vector").and_then(Value::as_list)?;
    parents
        .iter()
        .filter_map(Value::as_str)
        .find_map(|parent_id| {
            let parent = project.load_object_by_id(parent_id, LAYER_DATA).ok()?;
            find_param_inherited(project, &parent, key, name, depth - 1)
        })
}
/// The platform's DoIP tester address (`CP_DoIPLogicalTesterAddress`), read
/// once from the `PR_UDSOnIP` protocol pool. `None` on a CAN-only platform.
pub fn extract_doip_tester(project: &Project) -> Option<u16> {
    let layer = project
        .load_object_by_id("0.0.0@PR_UDSOnIP.pr", LAYER_DATA)
        .ok()?;
    find_param(&layer, "short_name", "CP_DoIPLogicalTesterAddress").map(|v| v as u16)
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
            obj.iter()
                .find_map(|(_, child)| find_param(child, key, name))
        }
        Value::List(list) => list.iter().find_map(|child| find_param(child, key, name)),
        _ => None,
    }
}

/// Extract the platform's `MCD_DB_LOGICAL_LINK` objects, keyed by the base
/// variant each one addresses.
///
/// The links live in the platform's `0.0.0@VI_<platform>.vi` vehicle-
/// information pool under generated `object_XXXXXXXX` ids, so the pool is
/// enumerated rather than looked up by name — it holds ~80 objects, so the
/// cost is negligible next to a base-variant pool.
///
/// The payload worth carrying forward is `long_name_id` (`SFT000<hh>`, `hh`
/// being the VAG address word). The gateway's installation-list parameters
/// carry the same id per node, which is how a node number resolves to a base
/// variant — and thence to that module's CAN addresses — with no hardcoded
/// address table. See `docs/gateway-installation-list.md`.
///
/// A platform with no VI pool yields an empty map; that is not an error.
pub fn extract_logical_links(
    project: &Project,
    translations: &Translations,
) -> Result<BTreeMap<String, LogicalLink>> {
    let mut out = BTreeMap::new();
    for pool_id in vi_pool_ids(project) {
        for object in project.load_pool_objects(&pool_id)? {
            if field(&object, "#OBJECT_TYPE").and_then(Value::as_str) != Some("MCD_DB_LOGICAL_LINK")
            {
                continue;
            }
            let Some(bv) = field(&object, "base_variant_id").and_then(Value::as_str) else {
                continue;
            };
            let str_field = |key: &str| {
                field(&object, key)
                    .and_then(Value::as_str)
                    .map(str::to_string)
            };
            let long_name_id = str_field("long_name_id");
            let link = LogicalLink {
                short_name: str_field("short_name"),
                long_name: str_field("long_name"),
                translated_name: translations.lookup(long_name_id.as_deref()),
                long_name_id,
            };
            // A base variant can be reached by several links (a KWP link
            // alongside the UDS one); the first with a text id wins, since
            // that is the one carrying the node join key.
            match out.entry(bv.to_string()) {
                std::collections::btree_map::Entry::Vacant(e) => {
                    e.insert(link);
                }
                std::collections::btree_map::Entry::Occupied(mut e) => {
                    if e.get().long_name_id.is_none() && link.long_name_id.is_some() {
                        e.insert(link);
                    }
                }
            }
        }
    }
    Ok(out)
}

/// The platform's vehicle-information pools (`0.0.0@VI_<platform>.vi`).
///
/// Matched by shape rather than by composing the platform name, because the
/// pool's name need not equal its directory's.
fn vi_pool_ids(project: &Project) -> Vec<String> {
    let mut ids: Vec<String> = project
        .pool_ids()
        .filter(|id| id.contains("@VI_") && id.ends_with(".vi"))
        .map(str::to_string)
        .collect();
    ids.sort();
    ids
}
