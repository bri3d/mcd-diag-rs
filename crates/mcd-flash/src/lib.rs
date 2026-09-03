//! ODX-F flash container parsing.
//!
//! A container describes one ECU's flash job as data: ordered data blocks with
//! their payloads and sizes, the seed/key bytecode, the per-operation address
//! and length formats, per-block checksums and signatures, and the idents the
//! ECU must report before and after.
//!
//! ```no_run
//! # fn main() -> Result<(), mcd_flash::FlashError> {
//! let xml = std::fs::read_to_string("FL_example.odx").unwrap();
//! let container = mcd_flash::FlashContainer::parse(&xml)?;
//! let (mem, session) = container.sole_session().unwrap();
//! let alfids = session.alfids()?;
//! for block in mem.blocks_of(session)? {
//!     let payload = mem.payload_of(block)?;
//!     println!("{} {:?} {} bytes", block.short_name, block.block_type, payload.data.len());
//! }
//! # Ok(())
//! # }
//! ```

mod alfid;
mod be;
mod container;
mod error;
mod exec;
mod fallback;
mod plan;
mod request;
mod sequence;
#[cfg(test)]
mod test_fixtures;
mod version;

pub use alfid::{Alfids, FormatId};
pub use container::{
    method, BlockType, DataBlock, EcuMem, EcuMemConnector, FlashContainer, FlashData, Ident,
    IdentDesc, Segment, Session, SessionDesc, Signature,
};
pub use error::FlashError;
pub use exec::{flash, ExecOptions, FingerprintAttempt, Progress, UdsChannel};
pub use fallback::alfids_for_variant;
pub use plan::{FlashPlan, FlashStep, StepKind};
pub use request::{FieldValue, RequestBuilder};
pub use sequence::{
    missing_programming_services, supports_programming, unavailable_optional_services,
    Precondition, Sequence, ServiceCatalog, READINESS_CODE_NOT_RESET,
};
pub use version::SpecVersion;
