//! ODX-F flash container model and parser.

use std::collections::HashMap;
use std::str::FromStr;

use roxmltree::Node;

use crate::alfid::Alfids;
use crate::error::FlashError;
use crate::version::SpecVersion;

type Result<T> = std::result::Result<T, FlashError>;

/// Security method names used in `SECURITY-METHOD`.
pub mod method {
    pub const SA2: &str = "SA2";
    pub const ALFID: &str = "ALFID";
    pub const CRC: &str = "CRC";
    pub const CRC32: &str = "CRC32";
    pub const SIG: &str = "SIG";
    pub const SIG_DSDG2: &str = "SIG_DSDG2";
    pub const SIG_SUP: &str = "SIG_SUP";
    pub const PVD: &str = "PVD";
    pub const IVD_PROGHASH_SHA256: &str = "IVD_PROGHASH_SHA256";

    /// Methods whose `FW-CHECKSUM` is a block checksum.
    pub const CHECKSUM_METHODS: &[&str] = &[CRC, CRC32];
    /// Methods whose `FW-SIGNATURE` is a per-block signature.
    pub const SIGNATURE_METHODS: &[&str] = &[SIG, SIG_DSDG2, SIG_SUP, PVD, IVD_PROGHASH_SHA256];
}

/// SDG captions and their `SD` keys.
mod sdg {
    pub const ECU_MEM_SPEC: &str = "SDGC_ECUMEMSPEC";
    pub const VW80126: &str = "SDGC_VW80126";
    /// Tried in order under [`ECU_MEM_SPEC`].
    pub const ECU_MEM_SPEC_KEYS: &[&str] = &["VERSION", "ECU-MEM-SPEC-VERSION"];
    pub const VW80126_KEY: &str = "VW80126-VERSION";
    pub const LOGICAL_BLOCK_INDEX: &str = "LOGICAL-BLOCK-INDEX";
}

/// A whole `<FLASH>` document.
#[derive(Debug, Clone)]
pub struct FlashContainer {
    pub id: String,
    pub short_name: String,
    pub long_name: Option<String>,
    pub ecu_mems: Vec<EcuMem>,
    pub connectors: Vec<EcuMemConnector>,
}

/// One `<ECU-MEM>`: its sessions plus the blocks and payloads they reference.
#[derive(Debug, Clone)]
pub struct EcuMem {
    pub id: String,
    pub short_name: String,
    pub long_name: Option<String>,
    pub sessions: Vec<Session>,
    /// Keyed by `DATABLOCK` `ID`.
    pub datablocks: HashMap<String, DataBlock>,
    /// Keyed by `FLASHDATA` `ID`.
    pub flashdata: HashMap<String, FlashData>,
}

/// One `<SESSION>`: an ordered set of blocks plus the parameters to flash them.
#[derive(Debug, Clone)]
pub struct Session {
    pub id: String,
    pub short_name: String,
    pub long_name: Option<String>,
    /// What the ECU must already report for this session to apply.
    pub expected_idents: Vec<Ident>,
    /// `DATABLOCK` ids in flash order.
    pub datablock_refs: Vec<String>,
    /// Seed/key bytecode from `SECURITY-METHOD="SA2"`.
    pub sa2: Option<Vec<u8>>,
    /// Raw `ALFID` byte field; interpret with [`Session::alfids`].
    pub alfid_bytes: Option<Vec<u8>>,
    /// `VALIDITY-FOR` (a `DATABLOCK` short name) to `FW-CHECKSUM`.
    pub checksums: HashMap<String, Vec<u8>>,
    /// `VALIDITY-FOR` to `FW-SIGNATURE`, for the signature methods.
    pub signatures: HashMap<String, Signature>,
    /// From `SDGC_ECUMEMSPEC`, else 2.0.0.
    pub ecu_mem_spec_version: SpecVersion,
    /// From `SDGC_VW80126`, else 1.2.0.
    pub vw80126_version: SpecVersion,
}

/// A `FW-SIGNATURE` and the method that produced it.
#[derive(Debug, Clone)]
pub struct Signature {
    pub method: String,
    pub bytes: Vec<u8>,
}

/// An `EXPECTED-IDENT` or `OWN-IDENT`. Values are right-trimmed.
#[derive(Debug, Clone)]
pub struct Ident {
    pub short_name: String,
    pub long_name: Option<String>,
    pub values: Vec<String>,
}

/// `DATABLOCK` `TYPE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockType {
    /// Payload to download.
    Data,
    /// Erase-only step; its payload is a placeholder.
    Erase,
    /// Flash driver downloaded before the data blocks.
    Driver,
    /// Erase and download in one step (VW80126 2.0).
    FlashData,
    Other(String),
}

impl BlockType {
    fn parse(s: &str) -> Self {
        match s {
            "DATA" => Self::Data,
            "ERASE" => Self::Erase,
            "DRIVER" => Self::Driver,
            "FLASH_DATA" => Self::FlashData,
            other => Self::Other(other.to_owned()),
        }
    }

    /// Whether this block is downloaded rather than only erased.
    pub fn carries_payload(&self) -> bool {
        matches!(self, Self::Data | Self::Driver | Self::FlashData)
    }

    /// Whether this block needs an eraseMemory routine before download.
    pub fn needs_erase(&self) -> bool {
        matches!(self, Self::Erase | Self::FlashData)
    }
}

#[derive(Debug, Clone)]
pub struct DataBlock {
    pub id: String,
    pub short_name: String,
    pub long_name: Option<String>,
    pub block_type: BlockType,
    /// `FLASHDATA` id holding this block's payload.
    pub flashdata_ref: String,
    pub segments: Vec<Segment>,
    /// What the ECU reports once this block is flashed.
    pub own_idents: Vec<Ident>,
    /// From `SDGC_LOGICBLOCKINDEX*`, when present.
    pub logical_block_index: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct Segment {
    pub id: String,
    pub short_name: String,
    /// `SOURCE-START-ADDRESS`, parsed as hex. Encode it to the width the
    /// operation's [`crate::FormatId`] gives; the source text width is
    /// formatting only.
    pub source_start_address: u64,
    /// On-wire payload length, decimal.
    pub compressed_size: Option<u64>,
    /// Length announced in RequestDownload, decimal.
    pub uncompressed_size: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct FlashData {
    pub id: String,
    pub short_name: String,
    /// `DATAFORMAT` `SELECTION`, e.g. `BINARY`.
    pub dataformat: Option<String>,
    /// `ENCRYPT-COMPRESS-METHOD`. Byte 0 is the RequestDownload
    /// dataFormatIdentifier: high nibble compression, low nibble encryption.
    pub encrypt_compress_method: Vec<u8>,
    pub data: Vec<u8>,
}

impl FlashData {
    /// The RequestDownload dataFormatIdentifier.
    pub fn data_format_identifier(&self) -> u8 {
        self.encrypt_compress_method.first().copied().unwrap_or(0)
    }

    pub fn compression_type(&self) -> u8 {
        self.data_format_identifier() >> 4
    }

    pub fn encryption_type(&self) -> u8 {
        self.data_format_identifier() & 0x0F
    }
}

/// An `<ECU-MEM-CONNECTOR>`: which layers and services drive this container.
#[derive(Debug, Clone)]
pub struct EcuMemConnector {
    pub id: String,
    pub short_name: String,
    pub session_descs: Vec<SessionDesc>,
    pub ident_descs: Vec<IdentDesc>,
    pub ecu_mem_ref: Option<String>,
    /// ECU-variant and base-variant short names, in the document's order.
    pub layer_refs: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SessionDesc {
    pub short_name: String,
    /// `DIRECTION`, e.g. `DOWNLOAD`.
    pub direction: Option<String>,
    /// `SESSION` short name this describes.
    pub session_snref: Option<String>,
    /// Job or service short name that runs it.
    pub diag_comm_snref: Option<String>,
}

/// Which service reads one ident, and which of its out-params holds the value.
#[derive(Debug, Clone)]
pub struct IdentDesc {
    pub diag_comm_snref: Option<String>,
    pub ident_if_snref: Option<String>,
    pub out_param_if_snref: Option<String>,
}

impl Session {
    /// Format identifiers for this session's requests.
    ///
    /// `Ok(None)` means the container declares none and the ECU-MEM spec
    /// version permits a fallback; the caller supplies defaults by ECU-variant
    /// name. An absent `ALFID` at 3.0.0 and above is an error.
    pub fn alfids(&self) -> Result<Option<Alfids>> {
        match &self.alfid_bytes {
            Some(bytes) => Ok(Some(Alfids::parse(bytes, self.vw80126_version)?)),
            None if self.ecu_mem_spec_version >= SpecVersion::V3_0_0 => {
                Err(FlashError::AlfidRequired {
                    session: self.short_name.clone(),
                    version: self.ecu_mem_spec_version,
                })
            }
            None => Ok(None),
        }
    }

    /// checkMemory record for `datablock_short_name`: signature then checksum,
    /// concatenated. Empty when the session declares neither.
    pub fn check_memory_record(&self, datablock_short_name: &str) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some(sig) = self.signatures.get(datablock_short_name) {
            out.extend_from_slice(&sig.bytes);
        }
        if let Some(sum) = self.checksums.get(datablock_short_name) {
            out.extend_from_slice(sum);
        }
        out
    }
}

impl EcuMem {
    /// This session's blocks in flash order.
    pub fn blocks_of(&self, session: &Session) -> Result<Vec<&DataBlock>> {
        session
            .datablock_refs
            .iter()
            .map(|id| {
                self.datablocks
                    .get(id)
                    .ok_or_else(|| FlashError::DanglingRef {
                        referrer: "DATABLOCK-REF",
                        target: id.clone(),
                    })
            })
            .collect()
    }

    /// The payload a block refers to.
    pub fn payload_of(&self, block: &DataBlock) -> Result<&FlashData> {
        self.flashdata
            .get(&block.flashdata_ref)
            .ok_or_else(|| FlashError::DanglingRef {
                referrer: "FLASHDATA-REF",
                target: block.flashdata_ref.clone(),
            })
    }
}

impl FlashContainer {
    /// Parses an ODX-F document.
    pub fn parse(xml: &str) -> Result<Self> {
        let doc = roxmltree::Document::parse(xml)?;
        let root = doc.root_element();
        if root.tag_name().name() != "ODX" {
            return Err(FlashError::NotOdx(root.tag_name().name().to_owned()));
        }
        let flash = child(root, "FLASH").ok_or(FlashError::NotFlashCategory)?;

        let ecu_mems = collect(flash, "ECU-MEMS", "ECU-MEM", parse_ecu_mem)?;
        let connectors = collect(
            flash,
            "ECU-MEM-CONNECTORS",
            "ECU-MEM-CONNECTOR",
            parse_connector,
        )?;

        Ok(Self {
            id: attr(flash, "ID").unwrap_or_default().to_owned(),
            short_name: text_child(flash, "SHORT-NAME").unwrap_or_default(),
            long_name: text_child(flash, "LONG-NAME"),
            ecu_mems,
            connectors,
        })
    }

    /// The single session of a single-ECU-MEM container, which every container
    /// seen in practice is.
    pub fn sole_session(&self) -> Option<(&EcuMem, &Session)> {
        match self.ecu_mems.as_slice() {
            [mem] => match mem.sessions.as_slice() {
                [session] => Some((mem, session)),
                _ => None,
            },
            _ => None,
        }
    }

    /// The connector referring to `mem`, falling back to a sole connector.
    pub fn connector_for(&self, mem: &EcuMem) -> Option<&EcuMemConnector> {
        self.connectors
            .iter()
            .find(|c| c.ecu_mem_ref.as_deref() == Some(mem.id.as_str()))
            .or(match self.connectors.as_slice() {
                [only] => Some(only),
                _ => None,
            })
    }

    /// Layer short names from `mem`'s connector.
    pub fn layer_refs_for(&self, mem: &EcuMem) -> &[String] {
        self.connector_for(mem)
            .map(|c| c.layer_refs.as_slice())
            .unwrap_or(&[])
    }

    /// Ident descriptors from `mem`'s connector.
    pub fn ident_descs_for(&self, mem: &EcuMem) -> &[IdentDesc] {
        self.connector_for(mem)
            .map(|c| c.ident_descs.as_slice())
            .unwrap_or(&[])
    }
}

// ── Element parsers ───────────────────────────────────────────────────────────

fn parse_ecu_mem(node: Node) -> Result<EcuMem> {
    let mem = child(node, "MEM").ok_or(FlashError::MissingChild {
        parent: "ECU-MEM",
        child: "MEM",
    })?;

    let sessions = collect(mem, "SESSIONS", "SESSION", parse_session)?;
    let datablocks = collect(mem, "DATABLOCKS", "DATABLOCK", parse_datablock)?
        .into_iter()
        .map(|b| (b.id.clone(), b))
        .collect();
    let flashdata = collect(mem, "FLASHDATAS", "FLASHDATA", parse_flashdata)?
        .into_iter()
        .map(|f| (f.id.clone(), f))
        .collect();

    Ok(EcuMem {
        id: attr(node, "ID").unwrap_or_default().to_owned(),
        short_name: text_child(node, "SHORT-NAME").unwrap_or_default(),
        long_name: text_child(node, "LONG-NAME"),
        sessions,
        datablocks,
        flashdata,
    })
}

fn parse_session(node: Node) -> Result<Session> {
    let short_name = text_child(node, "SHORT-NAME").unwrap_or_default();

    let expected_idents = collect(node, "EXPECTED-IDENTS", "EXPECTED-IDENT", parse_ident)?;

    let datablock_refs = children(node, "DATABLOCK-REFS")
        .filter(|n| n.tag_name().name() == "DATABLOCK-REF")
        .filter_map(|n| attr(n, "ID-REF").map(str::to_owned))
        .collect();

    let mut sa2 = None;
    let mut alfid_bytes = None;
    let mut checksums = HashMap::new();
    let mut signatures = HashMap::new();

    for sec in children(node, "SECURITYS").filter(|n| n.tag_name().name() == "SECURITY") {
        let Some(method) = text_child(sec, "SECURITY-METHOD") else {
            continue;
        };
        let signature = text_child(sec, "FW-SIGNATURE");
        let checksum = text_child(sec, "FW-CHECKSUM");
        let validity = text_child(sec, "VALIDITY-FOR");

        match method.as_str() {
            method::SA2 => {
                if let Some(s) = signature {
                    sa2 = Some(hex_bytes(&s, "SA2 FW-SIGNATURE")?);
                }
            }
            method::ALFID => {
                if let Some(s) = signature {
                    alfid_bytes = Some(hex_bytes(&s, "ALFID FW-SIGNATURE")?);
                }
            }
            m => {
                // Checksum and signature entries are keyed by the datablock
                // short name in VALIDITY-FOR; without one there is nothing to
                // attach them to.
                let Some(validity) = validity else { continue };
                if method::CHECKSUM_METHODS.contains(&m) {
                    if let Some(c) = checksum {
                        checksums.insert(validity, hex_bytes(&c, "FW-CHECKSUM")?);
                    }
                } else if method::SIGNATURE_METHODS.contains(&m) {
                    if let Some(s) = signature {
                        signatures.insert(
                            validity,
                            Signature {
                                method: m.to_owned(),
                                bytes: hex_bytes(&s, "FW-SIGNATURE")?,
                            },
                        );
                    }
                } else {
                    tracing::debug!(method = m, "ignoring unknown SECURITY-METHOD");
                }
            }
        }
    }

    let sdgs = parse_sdgs(node);
    let ecu_mem_spec_version = sdg::ECU_MEM_SPEC_KEYS
        .iter()
        .find_map(|k| sdg_value(&sdgs, sdg::ECU_MEM_SPEC, k))
        .map(|v| SpecVersion::from_str(&v))
        .transpose()?
        .unwrap_or(SpecVersion::V2_0_0);
    let vw80126_version = sdg_value(&sdgs, sdg::VW80126, sdg::VW80126_KEY)
        .map(|v| SpecVersion::from_str(&v))
        .transpose()?
        .unwrap_or(SpecVersion::V1_2_0);

    Ok(Session {
        id: attr(node, "ID").unwrap_or_default().to_owned(),
        short_name,
        long_name: text_child(node, "LONG-NAME"),
        expected_idents,
        datablock_refs,
        sa2,
        alfid_bytes,
        checksums,
        signatures,
        ecu_mem_spec_version,
        vw80126_version,
    })
}

fn parse_datablock(node: Node) -> Result<DataBlock> {
    let flashdata_ref = children_all(node)
        .find(|n| n.tag_name().name() == "FLASHDATA-REF")
        .and_then(|n| attr(n, "ID-REF"))
        .ok_or(FlashError::MissingChild {
            parent: "DATABLOCK",
            child: "FLASHDATA-REF",
        })?
        .to_owned();

    let logical_block_index = parse_sdgs(node)
        .values()
        .find_map(|kv| kv.get(sdg::LOGICAL_BLOCK_INDEX).cloned())
        .map(|v| parse_radix(&v, 16, "LOGICAL-BLOCK-INDEX"))
        .transpose()?;

    Ok(DataBlock {
        id: attr(node, "ID").unwrap_or_default().to_owned(),
        short_name: text_child(node, "SHORT-NAME").unwrap_or_default(),
        long_name: text_child(node, "LONG-NAME"),
        block_type: BlockType::parse(attr(node, "TYPE").unwrap_or_default()),
        flashdata_ref,
        segments: collect(node, "SEGMENTS", "SEGMENT", parse_segment)?,
        own_idents: collect(node, "OWN-IDENTS", "OWN-IDENT", parse_ident)?,
        logical_block_index,
    })
}

fn parse_segment(node: Node) -> Result<Segment> {
    let address = text_child(node, "SOURCE-START-ADDRESS")
        .ok_or(FlashError::MissingChild {
            parent: "SEGMENT",
            child: "SOURCE-START-ADDRESS",
        })
        .and_then(|s| parse_radix(&s, 16, "SOURCE-START-ADDRESS"))?;

    Ok(Segment {
        id: attr(node, "ID").unwrap_or_default().to_owned(),
        short_name: text_child(node, "SHORT-NAME").unwrap_or_default(),
        source_start_address: address,
        compressed_size: text_child(node, "COMPRESSED-SIZE")
            .map(|s| parse_radix(&s, 10, "COMPRESSED-SIZE"))
            .transpose()?,
        uncompressed_size: text_child(node, "UNCOMPRESSED-SIZE")
            .map(|s| parse_radix(&s, 10, "UNCOMPRESSED-SIZE"))
            .transpose()?,
    })
}

fn parse_flashdata(node: Node) -> Result<FlashData> {
    let ecm = text_child(node, "ENCRYPT-COMPRESS-METHOD")
        .map(|s| hex_bytes(&s, "ENCRYPT-COMPRESS-METHOD"))
        .transpose()?
        .unwrap_or_default();
    let data = text_child(node, "DATA")
        .map(|s| hex_bytes(&s, "DATA"))
        .transpose()?
        .unwrap_or_default();

    Ok(FlashData {
        id: attr(node, "ID").unwrap_or_default().to_owned(),
        short_name: text_child(node, "SHORT-NAME").unwrap_or_default(),
        dataformat: children_all(node)
            .find(|n| n.tag_name().name() == "DATAFORMAT")
            .and_then(|n| attr(n, "SELECTION"))
            .map(str::to_owned),
        encrypt_compress_method: ecm,
        data,
    })
}

fn parse_ident(node: Node) -> Result<Ident> {
    // EXPECTED-IDENT wraps its values in IDENT-VALUES; OWN-IDENT carries a
    // single IDENT-VALUE directly.
    let values = node
        .descendants()
        .filter(|n| n.tag_name().name() == "IDENT-VALUE")
        .filter_map(|n| n.text())
        .map(|t| t.trim_end().to_owned())
        .collect();

    Ok(Ident {
        short_name: text_child(node, "SHORT-NAME").unwrap_or_default(),
        long_name: text_child(node, "LONG-NAME"),
        values,
    })
}

fn parse_connector(node: Node) -> Result<EcuMemConnector> {
    let session_descs = children(node, "SESSION-DESCS")
        .filter(|n| n.tag_name().name() == "SESSION-DESC")
        .map(|n| SessionDesc {
            short_name: text_child(n, "SHORT-NAME").unwrap_or_default(),
            direction: attr(n, "DIRECTION").map(str::to_owned),
            session_snref: snref(n, "SESSION-SNREF"),
            diag_comm_snref: snref(n, "DIAG-COMM-SNREF"),
        })
        .collect();

    let ident_descs = children(node, "IDENT-DESCS")
        .filter(|n| n.tag_name().name() == "IDENT-DESC")
        .map(|n| IdentDesc {
            diag_comm_snref: snref(n, "DIAG-COMM-SNREF"),
            ident_if_snref: snref(n, "IDENT-IF-SNREF"),
            out_param_if_snref: snref(n, "OUT-PARAM-IF-SNREF"),
        })
        .collect();

    Ok(EcuMemConnector {
        id: attr(node, "ID").unwrap_or_default().to_owned(),
        short_name: text_child(node, "SHORT-NAME").unwrap_or_default(),
        session_descs,
        ident_descs,
        ecu_mem_ref: children_all(node)
            .find(|n| n.tag_name().name() == "ECU-MEM-REF")
            .and_then(|n| attr(n, "ID-REF"))
            .map(str::to_owned),
        layer_refs: children(node, "LAYER-REFS")
            .filter(|n| n.tag_name().name() == "LAYER-REF")
            .filter_map(|n| attr(n, "ID-REF").or_else(|| attr(n, "DOCREF")))
            .map(str::to_owned)
            .collect(),
    })
}

// ── SDG helpers ───────────────────────────────────────────────────────────────

/// Caption short name to its `SD` `SI` keys and values. Only direct `SD`
/// children count, so a nested `SDG` does not leak into its parent.
fn parse_sdgs(node: Node) -> HashMap<String, HashMap<String, String>> {
    let mut out: HashMap<String, HashMap<String, String>> = HashMap::new();
    for sdg in children(node, "SDGS").filter(|n| n.tag_name().name() == "SDG") {
        let Some(caption) = children_all(sdg)
            .find(|n| n.tag_name().name() == "SDG-CAPTION")
            .and_then(|c| text_child(c, "SHORT-NAME"))
        else {
            continue;
        };
        let entry = out.entry(caption).or_default();
        for sd in children_all(sdg).filter(|n| n.tag_name().name() == "SD") {
            if let (Some(si), Some(text)) = (attr(sd, "SI"), sd.text()) {
                entry.insert(si.to_owned(), text.trim().to_owned());
            }
        }
    }
    out
}

fn sdg_value(
    sdgs: &HashMap<String, HashMap<String, String>>,
    caption: &str,
    key: &str,
) -> Option<String> {
    sdgs.get(caption)?.get(key).cloned()
}

// ── XML helpers ───────────────────────────────────────────────────────────────

fn children_all<'a, 'i>(node: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(Node::is_element)
}

fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    children_all(node).find(|n| n.tag_name().name() == name)
}

/// Element children of `node`'s `wrapper` child, or nothing if absent.
fn children<'a, 'i>(node: Node<'a, 'i>, wrapper: &str) -> impl Iterator<Item = Node<'a, 'i>> {
    child(node, wrapper).into_iter().flat_map(children_all)
}

fn attr<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attribute(name)
}

fn text_child(node: Node, name: &str) -> Option<String> {
    child(node, name)
        .and_then(|n| n.text())
        .map(|t| t.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn snref(node: Node, name: &str) -> Option<String> {
    child(node, name)
        .and_then(|n| attr(n, "SHORT-NAME"))
        .map(str::to_owned)
}

/// Maps `wrapper`'s `item` children through `f`.
fn collect<'a, 'i, T>(
    node: Node<'a, 'i>,
    wrapper: &str,
    item: &str,
    f: impl Fn(Node<'a, 'i>) -> Result<T>,
) -> Result<Vec<T>> {
    children(node, wrapper)
        .filter(|n| n.tag_name().name() == item)
        .map(f)
        .collect()
}

fn hex_bytes(s: &str, context: &str) -> Result<Vec<u8>> {
    let cleaned: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    hex::decode(&cleaned).map_err(|source| FlashError::Hex {
        context: context.to_owned(),
        source,
    })
}

fn parse_radix(s: &str, radix: u32, context: &str) -> Result<u64> {
    let t = s.trim();
    u64::from_str_radix(t, radix).map_err(|_| FlashError::Number {
        context: context.to_owned(),
        value: t.to_owned(),
        radix,
    })
}
