//! Core diagnostic database types.
//!
//! These types — the recursive `DidDef` → `Structure` → `Parameter` → `Dop`
//! tree plus the per-section types (`Dtc`, `EcuVariantPattern`,
//! `FreezeFrameRecord`, `BasicSettingsFile`, `OutputTestsFile`,
//! `RoutingTable`) — are the output-JSON schema.  They are defined once in
//! the shared [`mcd_schema`] crate (the single source of truth for the
//! producer/consumer contract) and re-exported here so the historical
//! `crate::model::*` paths keep resolving unchanged.

pub use mcd_schema::*;
