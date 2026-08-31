//! Gateway installation list — which control modules the car actually has.
//!
//! The gateway (`BV_GatewUDS`) publishes the whole vehicle topology as a set
//! of 256-entry tables, one entry per **node**, readable with a plain UDS
//! `0x22` in the default session. Bit *i* of the 32-byte tables is node *i*;
//! byte *i* of the 256-byte tables is node *i*. Joining those tables per node
//! gives *coded / present / faults / bus* for every module in the car — a
//! whole-vehicle scan without probing 70 CAN ids, which is how ODIS builds
//! its control-module list.
//!
//! Nothing here is hardcoded: the node numbering, the per-node module names
//! and the value tables all come out of the MCD data.
//!
//! * A node's name is its parameter's `long_name_id`, which is `SFT000<hh>`
//!   with `hh` the **VAG address word** — `SFT00001` is "Engine electronics"
//!   (address 01), `SFT00017` the instrument cluster (address 17). That id is
//!   resolved to text at extract time (`Parameter::translated_name`).
//! * The **same** id is the `long_name_id` of the platform's
//!   `MCD_DB_LOGICAL_LINK` objects, carried into `Routing/<platform>/routing`
//!   as [`LogicalLink`](crate::model::LogicalLink). That is what ties a node
//!   to a base variant, and thence to that module's CAN addresses — so a row
//!   in the list can be clicked to connect to the module it names.
//!
//! See `docs/gateway-installation-list.md` for how the mechanism was derived
//! from the shipped MCD database.

use std::collections::{BTreeMap, HashMap};

use crate::codec::{decode_did, decode_structure_into, DecodedValue};
use crate::model::{CanAddresses, DidDef, Dop, Parameter, RoutingTable, Structure};

// ─── The DIDs ───────────────────────────────────────────────────────────────

/// Installation list, current installations — which nodes answer on the bus.
pub const PRESENT: u16 = 0x2A26;
/// Installation list, specified installations — which nodes are *coded* into
/// the gateway. Also an adaptation, so it is writable with `0x2E`.
pub const SPECIFIED: u16 = 0x04A3;
/// Installation list, additional installations.
pub const ADDITIONAL: u16 = 0x2A44;
/// Status of event memory — which node has DTCs stored.
pub const FAULTS: u16 = 0x2A28;
/// Readiness for bus sleep mode.
pub const SLEEP: u16 = 0x2A27;
/// Bus identification — which bus each node sits on (one byte per node).
pub const BUS: u16 = 0x2A2D;

/// Every installation-list DID, in the order the view reads and shows them.
///
/// `PRESENT` and `SPECIFIED` come first because their disagreement is the
/// diagnosis: present-but-not-coded is a module nobody coded in, coded-but-
/// not-present is the classic "no communication" fault.
pub const LIST_DIDS: [u16; 6] = [PRESENT, SPECIFIED, FAULTS, BUS, SLEEP, ADDITIONAL];

// ─── Catalog ────────────────────────────────────────────────────────────────

/// One node's identity, as the gateway's database names it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NodeDef {
    /// Node number — the low byte of the module's UDS request CAN id.
    pub node: u8,
    /// ODIS module name (`Engine electronics`). `None` when MCD leaves the
    /// node unnamed, or the extract ran without a translations file.
    pub name: Option<String>,
    /// `SFT000<hh>` text id — the join key to a base variant.
    pub sft_id: Option<String>,
}

/// How a table maps onto nodes. MCD models the same table two ways depending
/// on the gateway variant, and the difference is invisible from the DID alone.
#[derive(Debug, Clone)]
enum Layout {
    /// One named parameter per node (`…_Node_0x76`). The node is in the name,
    /// which is also where the module name comes from.
    PerNode(Vec<(u8, Parameter)>),
    /// One repeating `END-OF-PDU-FIELD` element covering the whole table
    /// (`ECU present Bit 0`…`Bit 7`, repeated). Nothing names a node, so the
    /// node **is** the sequential index of the decoded value — exactly the
    /// documented `byte * 8 + bit` rule. Current MQB gateways use this shape,
    /// so skipping it would leave the tab empty on those cars.
    Repeating(DidDef),
}

/// The number of nodes a gateway table describes.
const NODE_COUNT: usize = 256;

/// One installation-list DID and the node each of its parameters describes.
#[derive(Debug, Clone)]
pub struct Column {
    /// The `0x22` data identifier.
    pub did: u16,
    /// ODIS label for the whole table (`Installation list, current
    /// installations`).
    pub label: String,
    layout: Layout,
}

impl Column {
    /// Decode one `0x22` response payload into `node → value`.
    fn decode(&self, raw: &[u8]) -> BTreeMap<u8, DecodedValue> {
        match &self.layout {
            // Each node's parameter is decoded **on its own**, wrapped in a
            // throwaway single-parameter structure, rather than by decoding
            // the whole record and pairing rows with parameters by index. A
            // parameter carries its own absolute `byte_position` /
            // `bit_position`, so this reads the same bytes — and it is immune
            // to the row/parameter count diverging, which it does on the
            // gateway variants whose tables nest.
            Layout::PerNode(nodes) => nodes
                .iter()
                .filter_map(|(node, param)| {
                    let one = Structure {
                        long_name: None,
                        description: None,
                        byte_size: None,
                        parameters: vec![param.clone()],
                    };
                    let row = decode_structure_into(&one, raw).into_iter().next()?;
                    Some((*node, row.value))
                })
                .collect(),
            // The repeating field decodes to one depth-0 "(repeating)" marker
            // followed by the elements' leaf rows in table order, so position
            // among those rows is the node number.
            Layout::Repeating(def) => decode_did(def, raw)
                .into_iter()
                .filter(|row| row.depth > 0)
                .take(NODE_COUNT)
                .enumerate()
                .map(|(i, row)| (i as u8, row.value))
                .collect(),
        }
    }
}

/// The gateway's installation list, as described by the loaded database.
///
/// Built from whatever the connected ECU's catalogs actually contain — a
/// module that is not a gateway yields an empty catalog, which is how the GUI
/// decides whether to offer the tab at all.
#[derive(Debug, Clone, Default)]
pub struct InstallationCatalog {
    /// One entry per installation-list DID this ECU exposes, in [`LIST_DIDS`]
    /// order.
    pub columns: Vec<Column>,
    /// Every node named by any column, ascending by node number.
    pub nodes: BTreeMap<u8, NodeDef>,
}

impl InstallationCatalog {
    /// Build the catalog from the record definitions of a connected ECU.
    ///
    /// `catalogs` are searched in order for each [`LIST_DIDS`] entry — pass
    /// the measured-value table first and the adaptation table second, since
    /// `0x04A3` is an adaptation on some variants and a plain readable DID on
    /// others.
    pub fn build<'a>(catalogs: impl IntoIterator<Item = &'a BTreeMap<u16, &'a DidDef>>) -> Self {
        let catalogs: Vec<&BTreeMap<u16, &DidDef>> = catalogs.into_iter().collect();
        let mut columns = Vec::new();
        let mut nodes: BTreeMap<u8, NodeDef> = BTreeMap::new();

        for did in LIST_DIDS {
            let Some(def) = catalogs.iter().find_map(|c| c.get(&did)) else {
                continue;
            };
            let mut column_nodes = Vec::with_capacity(def.structure.parameters.len());
            for param in &def.structure.parameters {
                let Some(node) = param.long_name.as_deref().and_then(node_of) else {
                    continue;
                };
                // Only an `SFT…` id names a module. Other ids on these
                // parameters (e.g. the generic `MAS…` label every "control
                // module reference number" byte carries) are table
                // boilerplate, not a module name.
                let sft_id = param
                    .long_name_id
                    .as_deref()
                    .filter(|id| id.starts_with("SFT"))
                    .map(str::to_string);
                let entry = nodes.entry(node).or_insert_with(|| NodeDef {
                    node,
                    ..NodeDef::default()
                });
                if entry.sft_id.is_none() && sft_id.is_some() {
                    entry.name = param.translated_name.clone().filter(|s| !s.is_empty());
                    entry.sft_id = sft_id;
                }
                column_nodes.push((node, param.clone()));
            }

            let layout = if !column_nodes.is_empty() {
                Layout::PerNode(column_nodes)
            } else if is_repeating_table(&def.structure) {
                // The whole node space exists here, just unnamed; other
                // tables on the same ECU may still name some of it.
                for node in 0..NODE_COUNT {
                    nodes.entry(node as u8).or_insert_with(|| NodeDef {
                        node: node as u8,
                        ..NodeDef::default()
                    });
                }
                Layout::Repeating((*def).clone())
            } else {
                // Neither shape — nothing to show for this table.
                continue;
            };
            columns.push(Column {
                did,
                label: def.display_name().unwrap_or("").to_string(),
                layout,
            });
        }
        InstallationCatalog { columns, nodes }
    }

    /// Whether this ECU publishes an installation list at all.
    pub fn is_empty(&self) -> bool {
        self.columns.is_empty() || self.nodes.is_empty()
    }

    /// Join the raw `0x22` responses into one row per node.
    ///
    /// `responses` maps DID → payload (after the service id and DID echo);
    /// missing DIDs simply leave their cells empty, so a partial read still
    /// renders. `resolver` attaches each node's base variant and CAN
    /// addresses; pass `None` when the platform has no routing table.
    pub fn join(
        &self,
        responses: &BTreeMap<u16, Vec<u8>>,
        resolver: Option<&NodeResolver>,
    ) -> Vec<InstallationRow> {
        let decoded: Vec<(u16, BTreeMap<u8, DecodedValue>)> = self
            .columns
            .iter()
            .filter_map(|c| Some((c.did, c.decode(responses.get(&c.did)?))))
            .collect();

        self.nodes
            .values()
            .map(|def| {
                let cells = decoded
                    .iter()
                    .filter_map(|(did, by_node)| Some((*did, by_node.get(&def.node)?.clone())))
                    .collect();
                let (base_variant, addresses) = match resolver.and_then(|r| r.resolve(def)) {
                    Some((bv, addr)) => (Some(bv.to_string()), Some(addr)),
                    None => (None, None),
                };
                InstallationRow {
                    node: def.node,
                    name: def.name.clone(),
                    cells,
                    base_variant,
                    addresses,
                }
            })
            .collect()
    }
}

/// One joined row of the installation list — everything known about one node.
#[derive(Debug, Clone)]
pub struct InstallationRow {
    pub node: u8,
    /// ODIS module name, when the database names this node.
    pub name: Option<String>,
    /// DID → decoded cell, for the DIDs that were read.
    pub cells: BTreeMap<u16, DecodedValue>,
    /// Base variant this node resolves to, when the routing table has one.
    pub base_variant: Option<String>,
    /// That base variant's CAN addresses.
    pub addresses: Option<CanAddresses>,
}

impl InstallationRow {
    /// The decoded label for one DID's cell (`available.`, `Comfort data bus`).
    pub fn label(&self, did: u16) -> Option<&str> {
        match self.cells.get(&did)? {
            DecodedValue::Enum { label, .. } => Some(label),
            _ => None,
        }
    }

    /// The raw coded value of one DID's cell.
    pub fn code(&self, did: u16) -> Option<i64> {
        match self.cells.get(&did)? {
            DecodedValue::Enum { code, .. } => Some(*code),
            DecodedValue::Int(v) => Some(*v),
            DecodedValue::UInt(v) => Some(*v as i64),
            _ => None,
        }
    }

    /// Whether a one-bit table has this node's bit set.
    pub fn flag(&self, did: u16) -> Option<bool> {
        Some(self.code(did)? != 0)
    }

    /// Whether this node is part of the car — coded into the gateway, seen on
    /// the bus, or reported as an additional installation.
    pub fn is_installed(&self) -> bool {
        [PRESENT, SPECIFIED, ADDITIONAL]
            .iter()
            .any(|did| self.flag(*did) == Some(true))
    }

    /// The classic installation-list faults, as a short phrase — `None` when
    /// coded and present agree (or neither was read).
    ///
    /// *Coded but not present* is "no communication": the gateway expects the
    /// module and it isn't answering. *Present but not coded* is a module
    /// physically on the bus that nobody coded in.
    pub fn mismatch(&self) -> Option<&'static str> {
        match (self.flag(SPECIFIED), self.flag(PRESENT)) {
            (Some(true), Some(false)) => Some("coded, not present"),
            (Some(false), Some(true)) => Some("present, not coded"),
            _ => None,
        }
    }
}

// ─── Node → base variant ────────────────────────────────────────────────────

/// Resolves a gateway node to the base variant it names.
///
/// Two routes, tried in order:
///
/// 1. **By text id** — the node's `SFT000<hh>` matched against the
///    `long_name_id` of the platform's logical links. Exact, and the reason
///    the extract carries links into the routing table at all.
/// 2. **By CAN id** — the node number *is* the low byte of the module's UDS
///    request id, so the request id can be reconstructed and looked up. This
///    covers the nodes MCD leaves unnamed, which have no text id to match.
#[derive(Debug, Clone)]
pub struct NodeResolver {
    /// `SFT…` → BV short name.
    by_sft: HashMap<String, String>,
    /// Request CAN id → BV short name.
    by_tx: HashMap<u32, String>,
    /// BV short name → addresses.
    addresses: HashMap<String, CanAddresses>,
}

impl NodeResolver {
    /// Build a resolver from a platform's routing table.
    pub fn new(table: &RoutingTable) -> Self {
        // A UDS base variant and its KWP2000/TP2.0 sibling can share a text
        // id; the UDS one is what the installation list should offer, so it
        // wins regardless of map order.
        let mut by_sft: HashMap<String, String> = HashMap::new();
        for (bv, link) in &table.links {
            let Some(sft) = link.long_name_id.clone() else {
                continue;
            };
            let is_uds = table
                .addresses
                .get(bv)
                .is_none_or(|a| a.protocol == crate::model::Protocol::Uds);
            match by_sft.entry(sft) {
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(bv.clone());
                }
                std::collections::hash_map::Entry::Occupied(mut e) => {
                    let held_is_uds = table
                        .addresses
                        .get(e.get())
                        .is_none_or(|a| a.protocol == crate::model::Protocol::Uds);
                    if is_uds && !held_is_uds {
                        e.insert(bv.clone());
                    }
                }
            }
        }
        // A KWP2000/TP2.0 entry's `tx` is the shared TP2.0 setup id, not a
        // per-module request id, so it would collide across modules; only UDS
        // entries take part in the CAN-id route.
        let by_tx = table
            .addresses
            .iter()
            .filter(|(_, a)| a.protocol == crate::model::Protocol::Uds)
            .map(|(bv, a)| (a.tx, bv.clone()))
            .collect();
        let addresses = table
            .addresses
            .iter()
            .map(|(bv, a)| (bv.clone(), *a))
            .collect();
        NodeResolver {
            by_sft,
            by_tx,
            addresses,
        }
    }

    /// The base variant a node names, with its CAN addresses.
    pub fn resolve(&self, def: &NodeDef) -> Option<(&str, CanAddresses)> {
        let bv = def
            .sft_id
            .as_deref()
            .and_then(|sft| self.by_sft.get(sft))
            .or_else(|| {
                request_ids(def.node)
                    .iter()
                    .find_map(|tx| self.by_tx.get(tx))
            })?;
        Some((bv.as_str(), *self.addresses.get(bv)?))
    }
}

/// The UDS request CAN ids a node number could be addressed by.
///
/// * Nodes `0x76`–`0x7F` are the OBD-legislated window: node `0x76 + k` is
///   `0x7E0 + k` (engine `0x76` → `0x7E0`, transmission `0x77` → `0x7E1`).
/// * Nodes `0xE0`–`0xEF` are the other side of that collision — `0x700 + node`
///   would land back in the OBD window and silently resolve node `0xE0` to the
///   *engine*. Nodes `0x01`–`0x09` and `0xF0`–`0xF7` are aliases whose primary
///   node sits elsewhere, so `0x700 + node` is equally meaningless there.
///   All three ranges get the 29-bit form only, and otherwise resolve by text
///   id or not at all — no answer beats a confidently wrong one.
/// * Everything else is `0x700 + node` in the 11-bit range, or
///   `0x17FC00nn` for the modules on 29-bit normal-fixed addressing.
pub fn request_ids(node: u8) -> Vec<u32> {
    match node {
        0x76..=0x7F => vec![0x7E0 + u32::from(node - 0x76)],
        0x01..=0x09 | 0xE0..=0xF7 => vec![0x17FC_0000 + u32::from(node)],
        _ => vec![0x700 + u32::from(node), 0x17FC_0000 + u32::from(node)],
    }
}

/// Whether a table is the single repeating `END-OF-PDU-FIELD` shape, whose
/// elements enumerate the node space positionally rather than by name.
fn is_repeating_table(structure: &Structure) -> bool {
    let [only] = structure.parameters.as_slice() else {
        return false;
    };
    let Some(Dop::EndOfPdu {
        structure: element, ..
    }) = only.dop.as_ref()
    else {
        return false;
    };
    // A fixed-size element of plain leaf parameters — anything else and
    // "position among the decoded rows" stops meaning "node".
    element.byte_size.is_some_and(|n| n > 0)
        && !element.parameters.is_empty()
        && element
            .parameters
            .iter()
            .all(|p| matches!(p.dop, Some(Dop::Leaf(_))))
}

/// Parse the node number out of a gateway parameter's engineering long name.
///
/// The names run `…_Node_0xNN` (and `…_Node__0xNN` on the control-module
/// reference table), so the trailing `_0x` plus two hex digits is the node.
fn node_of(long_name: &str) -> Option<u8> {
    let (head, tail) = long_name.rsplit_once("_0x")?;
    if !head.contains("Node") || tail.len() != 2 {
        return None;
    }
    u8::from_str_radix(tail, 16).ok()
}

// ─── Tests ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{LogicalLink, Protocol};
    use serde_json::json;

    fn bit_table(did: u16, name: &str, nodes: &[(u8, u32, u32, Option<&str>)]) -> DidDef {
        let params: Vec<serde_json::Value> = nodes
            .iter()
            .map(|(node, byte, bit, sft)| {
                json!({
                    "long_name": format!("Gateway_Component_List_Present_Node_0x{node:02X}"),
                    "long_name_id": sft,
                    "translated_name": sft.map(|_| "Engine electronics"),
                    "byte_position": byte,
                    "bit_position": bit,
                    "parameter_type": "VALUE",
                    "dop": {
                        "type": "DOP",
                        "coded_base_data_type": "A_UINT32",
                        "bit_length": 1,
                        "compu_category": "TEXTTABLE",
                        "compu_scales": [
                            { "lower_limit": 0, "upper_limit": 0, "long_name": "System not present" },
                            { "lower_limit": 1, "upper_limit": 1, "long_name": "System present" }
                        ]
                    }
                })
            })
            .collect();
        serde_json::from_value(json!({
            "did": did,
            "long_name": name,
            "structure": { "type": "STRUCTURE", "parameters": params },
        }))
        .unwrap()
    }

    #[test]
    fn node_numbers_parse_from_both_naming_shapes() {
        assert_eq!(
            node_of("Gateway_Component_List_Present_Node_0x76"),
            Some(0x76)
        );
        assert_eq!(
            node_of("Gateway_Component_List_Allocation_Node__0x01"),
            Some(0x01)
        );
        assert_eq!(node_of("Something_Else_0xAB"), None);
        assert_eq!(node_of("Gateway_Component_List_Present"), None);
    }

    #[test]
    fn obd_window_nodes_do_not_use_the_0x700_rule() {
        assert_eq!(request_ids(0x76), vec![0x7E0]);
        assert_eq!(request_ids(0x7C), vec![0x7E6]);
        assert_eq!(request_ids(0x0E), vec![0x70E, 0x17FC_000E]);
        assert_eq!(request_ids(0x84), vec![0x784, 0x17FC_0084]);
    }

    /// The other side of the OBD-window collision: `0x700 + 0xE0` is the
    /// engine's request id, so node 0xE0 must not claim the engine.
    #[test]
    fn collision_and_alias_ranges_skip_the_0x700_rule() {
        for node in [0x01u8, 0x09, 0xE0, 0xE6, 0xF1, 0xF7] {
            assert_eq!(
                request_ids(node),
                vec![0x17FC_0000 + u32::from(node)],
                "node 0x{node:02X} must not use the 0x700 + node rule"
            );
        }
    }

    /// The end-to-end join: two tables, one byte of payload each, decoded and
    /// paired per node.
    #[test]
    fn joins_present_and_specified_per_node() {
        // Nodes 0x00..0x02 in bits 0..2 of byte 0; 0x01 carries the text id.
        let nodes = [
            (0x00u8, 0u32, 0u32, None),
            (0x01, 0, 1, Some("SFT00001")),
            (0x02, 0, 2, None),
        ];
        let present = bit_table(PRESENT, "present", &nodes);
        let specified = bit_table(SPECIFIED, "specified", &nodes);
        let mwb: BTreeMap<u16, &DidDef> =
            BTreeMap::from([(PRESENT, &present), (SPECIFIED, &specified)]);
        let catalog = InstallationCatalog::build([&mwb]);
        assert_eq!(catalog.columns.len(), 2);
        assert_eq!(catalog.nodes.len(), 3);
        assert_eq!(
            catalog.nodes[&0x01].name.as_deref(),
            Some("Engine electronics")
        );

        // present = 0b011 (nodes 0 and 1), specified = 0b101 (nodes 0 and 2).
        let responses = BTreeMap::from([(PRESENT, vec![0b011]), (SPECIFIED, vec![0b101])]);
        let rows = catalog.join(&responses, None);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].flag(PRESENT), Some(true));
        assert_eq!(rows[0].mismatch(), None);
        assert_eq!(rows[1].mismatch(), Some("present, not coded"));
        assert_eq!(rows[2].mismatch(), Some("coded, not present"));
        assert!(rows.iter().all(|r| r.is_installed()));
        assert_eq!(rows[1].label(PRESENT), Some("System present"));
    }

    /// The other shape: a single repeating end-of-PDU element with no node
    /// names at all. The node is the position of the decoded bit.
    #[test]
    fn repeating_tables_number_nodes_by_position() {
        let def: DidDef = serde_json::from_value(json!({
            "did": PRESENT,
            "long_name": "Gateway Component List present",
            "structure": { "type": "STRUCTURE", "parameters": [{
                "long_name": "ECUs present",
                "byte_position": 0,
                "bit_position": 0,
                "parameter_type": "VALUE",
                "dop": {
                    "type": "END-OF-PDU-FIELD",
                    "structure": {
                        "type": "STRUCTURE",
                        "byte_size": 1,
                        "parameters": (0..8).map(|bit| json!({
                            "long_name": format!("ECU present Bit {bit}"),
                            "byte_position": 0,
                            "bit_position": bit,
                            "parameter_type": "VALUE",
                            "dop": {
                                "type": "DOP",
                                "coded_base_data_type": "A_UINT32",
                                "bit_length": 1,
                                "compu_category": "TEXTTABLE",
                                "compu_scales": [
                                    { "lower_limit": 0, "upper_limit": 0, "long_name": "offline" },
                                    { "lower_limit": 1, "upper_limit": 1, "long_name": "online" }
                                ]
                            }
                        })).collect::<Vec<_>>()
                    }
                }
            }]}
        }))
        .unwrap();
        let mwb: BTreeMap<u16, &DidDef> = BTreeMap::from([(PRESENT, &def)]);
        let catalog = InstallationCatalog::build([&mwb]);
        // The whole node space is described, even though nothing names it.
        assert_eq!(catalog.nodes.len(), 256);
        assert!(catalog.nodes.values().all(|n| n.name.is_none()));

        // Two bytes: node 0 and node 9 set.
        let responses = BTreeMap::from([(PRESENT, vec![0b0000_0001u8, 0b0000_0010])]);
        let rows = catalog.join(&responses, None);
        let by_node: BTreeMap<u8, bool> = rows
            .iter()
            .filter_map(|r| Some((r.node, r.flag(PRESENT)?)))
            .collect();
        assert_eq!(by_node.len(), 16, "two bytes describe sixteen nodes");
        assert!(by_node[&0], "node 0 (byte 0 bit 0) should be set");
        assert!(by_node[&9], "node 9 (byte 1 bit 1) should be set");
        assert!(!by_node[&1]);
        assert!(!by_node[&8]);
        assert_eq!(rows.iter().filter(|r| r.is_installed()).count(), 2);
    }

    #[test]
    fn resolves_by_text_id_then_by_can_id() {
        let mut table = RoutingTable {
            platform: "X".into(),
            ..RoutingTable::default()
        };
        table.addresses.insert(
            "BV_EnginContrModul1UDS".into(),
            CanAddresses {
                tx: 0x7E0,
                rx: 0x7E8,
                ..Default::default()
            },
        );
        table.addresses.insert(
            "BV_CentrElectUDS".into(),
            CanAddresses {
                tx: 0x70E,
                rx: 0x778,
                ..Default::default()
            },
        );
        // A TP2.0 stub shares the setup id with every other KWP module — it
        // must not win the CAN-id lookup for node 0x00.
        table.addresses.insert(
            "BV_LegacyKWP2000CAN20".into(),
            CanAddresses {
                tx: 0x200,
                rx: 0x201,
                protocol: Protocol::Kwp2000Tp20,
                ..Default::default()
            },
        );
        table.links.insert(
            "BV_EnginContrModul1UDS".into(),
            LogicalLink {
                long_name_id: Some("SFT00001".into()),
                ..LogicalLink::default()
            },
        );
        // A KWP sibling sharing the text id must not win — and it sorts first.
        table.addresses.insert(
            "BV_EnginContrModul1KWP2000CAN20".into(),
            CanAddresses {
                tx: 0x200,
                rx: 0x201,
                protocol: Protocol::Kwp2000Tp20,
                ..Default::default()
            },
        );
        table.links.insert(
            "BV_EnginContrModul1KWP2000CAN20".into(),
            LogicalLink {
                long_name_id: Some("SFT00001".into()),
                ..LogicalLink::default()
            },
        );
        let resolver = NodeResolver::new(&table);

        // By text id — note the node number (0x76) is *not* 0x700+0x0E.
        let engine = NodeDef {
            node: 0x76,
            name: None,
            sft_id: Some("SFT00001".into()),
        };
        assert_eq!(
            resolver.resolve(&engine).unwrap().0,
            "BV_EnginContrModul1UDS"
        );

        // By CAN id — an unnamed node still resolves through 0x700 + node.
        let bcm = NodeDef {
            node: 0x0E,
            name: None,
            sft_id: None,
        };
        assert_eq!(resolver.resolve(&bcm).unwrap().0, "BV_CentrElectUDS");

        let unknown = NodeDef {
            node: 0x33,
            name: None,
            sft_id: None,
        };
        assert!(resolver.resolve(&unknown).is_none());
    }
}
