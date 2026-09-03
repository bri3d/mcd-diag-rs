//! Errors raised while reading a flash container.

use mcd_db::encode::hex_bytes;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum FlashError {
    #[error("XML parse error: {0}")]
    Xml(#[from] roxmltree::Error),

    #[error("{context}: invalid hex ({source})")]
    Hex {
        context: String,
        #[source]
        source: hex::FromHexError,
    },

    #[error("{context}: expected a {radix}-radix integer, got {value:?}")]
    Number {
        context: String,
        value: String,
        radix: u32,
    },

    #[error("cannot parse {value:?} as a specification version ({what})")]
    Version { value: String, what: &'static str },

    #[error("document root is <{0}>, expected <ODX>")]
    NotOdx(String),

    #[error("no <FLASH> element — this is not an ODX-F flash container")]
    NotFlashCategory,

    #[error("{parent}: missing required child <{child}>")]
    MissingChild {
        parent: &'static str,
        child: &'static str,
    },

    /// Shorter than the spec version requires. Longer is tolerated.
    #[error("ALFID is {got} byte(s), but VW80126 {version} needs at least {need}: {bytes}")]
    AlfidTooShort {
        got: usize,
        need: usize,
        version: crate::SpecVersion,
        bytes: String,
    },

    /// No `ALFID` security at an ECU-MEM spec version that requires one. Below
    /// 3.0.0 the caller falls back to an ECU-variant name table instead.
    #[error("session {session:?} has no ALFID security, required by ECU-MEM spec {version}")]
    AlfidRequired {
        session: String,
        version: crate::SpecVersion,
    },

    #[error("{referrer} references {target:?}, which is not in the container")]
    DanglingRef {
        referrer: &'static str,
        target: String,
    },

    #[error("unsupported container: {what}")]
    UnsupportedContainer { what: &'static str },

    #[error("block {block:?} has unknown TYPE {block_type:?}")]
    UnknownBlockType { block: String, block_type: String },

    #[error("block {block:?} is downloaded but declares no UNCOMPRESSED-SIZE")]
    MissingSize { block: String },

    #[error("service {service:?} cannot be encoded: {why}")]
    ServiceNotEncodable { service: String, why: &'static str },

    #[error("service {service:?}, parameter {parameter:?}: {why}")]
    ParameterNotEncodable {
        service: String,
        parameter: String,
        why: &'static str,
    },

    #[error("transport: {0}")]
    Transport(String),

    #[error("ECU reports {ident} = {found:?}, but this container expects one of {expected:?}")]
    IdentMismatch {
        ident: String,
        found: String,
        expected: Vec<String>,
    },

    /// `checkProgrammingPreconditions` answered positively but named
    /// conditions the ECU will not program under.
    #[error("the ECU reports unfulfilled programming preconditions: {}", .conditions.join(", "))]
    UnfulfilledPreconditions { conditions: Vec<String> },

    /// A functionally addressed request was needed on a channel that has no
    /// functional address — a hardware ISO 15765 channel, or DoIP.
    #[error("this channel has no functional address")]
    NoFunctionalChannel,

    /// No fingerprint record the caller offered was accepted. Fatal: VW ECUs
    /// refuse eraseMemory with requestSequenceError until one is written.
    #[error("the ECU refused every fingerprint record — {}", .attempts.join("; "))]
    FingerprintRefused { attempts: Vec<String> },

    /// One request of the sequence refused, with the step that sent it and the
    /// request bytes — a bare NRC names neither.
    #[error("{step} ({request}): {source}")]
    Step {
        step: String,
        request: String,
        #[source]
        source: Box<FlashError>,
    },

    #[error("no service with semantic {semantic:?} named {wanted:?} in {bv:?}")]
    ServiceNotFound {
        bv: String,
        semantic: &'static str,
        wanted: &'static str,
    },
}

impl FlashError {
    /// Wraps a refusal with the step that sent `request`.
    pub(crate) fn step(step: &str, request: &[u8], source: FlashError) -> FlashError {
        FlashError::Step {
            step: step.to_owned(),
            request: hex_preview(request),
            source: Box::new(source),
        }
    }
}

/// [`hex_bytes`], truncated: a `TransferData` request carries kilobytes.
fn hex_preview(bytes: &[u8]) -> String {
    const HEAD: usize = 12;
    match bytes.len() {
        n if n <= HEAD => hex_bytes(bytes),
        n => format!("{} … {n} bytes", hex_bytes(&bytes[..HEAD])),
    }
}
