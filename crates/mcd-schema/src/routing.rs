//! `Routing/<platform>/routing` — per-base-variant addressing.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::displayed;
use crate::hex::{hex_u16, hex_u32, hex_u32_opt};

/// Diagnostic application transport for a base variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Protocol {
    /// UDS (ISO 14229) over ISO-TP — the default for all modern ECUs.
    #[default]
    Uds,
    /// VW "KWP2000 on CAN": the UDS-compatible service set over VW TP2.0.
    Kwp2000Tp20,
}

/// VW TP2.0 channel addressing for a base variant — the inputs the `automotive`
/// crate's `tp20` module needs to open a channel. Present only when
/// `protocol == Kwp2000Tp20`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tp20Addressing {
    /// ECU logical (destination) address — e.g. `0x01` for the engine.
    pub dest: u8,
    /// Channel-setup request id (tester → ECU) — e.g. `0x200`.
    #[serde(with = "hex_u32")]
    pub setup_id: u32,
    /// CAN id the ECU transmits from within the connection — e.g. `0x300`.
    #[serde(with = "hex_u32")]
    pub ecu_tx_id: u32,
}

/// DoIP (ISO 13400-2) logical addressing for a base variant, from the
/// `PR_UDSOnIP*` comparams. Present only on platforms with an Ethernet
/// diagnostic stack; the CAN fields stay valid alongside it, since DoIP is an
/// alternative transport for the same UDS base variant rather than a protocol
/// of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoIpAddressing {
    /// `CP_DoIPLogicalEcuAddress` — logical target address of this ECU.
    #[serde(with = "hex_u16")]
    pub ecu_address: u16,
    /// `CP_DoIPLogicalTesterAddress` — the address we claim (platform-wide).
    #[serde(with = "hex_u16")]
    pub tester_address: u16,
}

/// Per-base-variant addressing. For [`Protocol::Uds`] the `tx`/`rx` ISO-TP
/// pair drives the channel; for [`Protocol::Kwp2000Tp20`] the `tp20` field does,
/// and `tx`/`rx` hold the TP2.0 setup request/response ids for reference.
/// `doip` is filled in as well when the platform has an Ethernet stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CanAddresses {
    /// Tester → ECU (physical request ID).
    #[serde(with = "hex_u32")]
    pub tx: u32,
    /// ECU → tester (USDT response ID).
    #[serde(with = "hex_u32")]
    pub rx: u32,
    /// Diagnostic transport — defaults to `Uds` for back-compatibility with
    /// routing tables written before TP2.0 support.
    #[serde(default)]
    pub protocol: Protocol,
    /// TP2.0 channel addressing; `Some` only for [`Protocol::Kwp2000Tp20`].
    pub tp20: Option<Tp20Addressing>,
    /// DoIP logical addressing; `Some` when the platform has an Ethernet stack.
    pub doip: Option<DoIpAddressing>,
    /// `CP_CanFuncReqId` — the functional request id (VW: `0x700`) used by
    /// [`Addressing::Functional`] services. Responses still arrive on `rx`.
    #[serde(default, with = "hex_u32_opt")]
    pub func_tx: Option<u32>,
}

/// A base variant's `MCD_DB_LOGICAL_LINK` identity, from the platform's
/// `0.0.0@VI_<platform>.vi` pool. `long_name_id` (`SFT000<hh>`, `hh` = VAG
/// address word) is the gateway installation-list join key.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogicalLink {
    /// Link short name (`LL_HeadUpDisplUDS`).
    pub short_name: Option<String>,
    /// MCD engineering long name (`Head Up Display UDS`).
    pub long_name: Option<String>,
    /// `SFT000<hh>` — the text id shared with the gateway's node parameters.
    pub long_name_id: Option<String>,
    /// `long_name_id` resolved through `TRANSLATEDTEXT.csv` at extract time
    /// (`Head-Up-Display`).  `None` without a translations file.
    pub translated_name: Option<String>,
}

impl LogicalLink {
    /// Best display string: the ODIS translation, else the MCD long name.
    pub fn display_name(&self) -> Option<&str> {
        displayed(&self.translated_name, &self.long_name)
    }
}

/// A per-platform table of CAN addresses, one entry per Base Variant —
/// the shape of `Routing/<platform>/routing.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RoutingTable {
    /// Platform short name (`VW37X`, `AU37X`, ...).
    pub platform: String,
    /// BV short name → CAN addresses.
    pub addresses: BTreeMap<String, CanAddresses>,
    /// BV short name → its vehicle-information logical link.  Defaulted so a
    /// routing table written before logical links were extracted still loads.
    #[serde(default)]
    pub links: BTreeMap<String, LogicalLink>,
}
