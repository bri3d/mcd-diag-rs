//! The output schema for MCD diagnostic data — the single source of truth
//! for the contract between the `mcd-extract` producer and the
//! `mcd-db` consumer.
//!
//! * [`DidDef`] — one entry of a `PIDs/MWB_*` / `Adapts/ADP_*` /
//!   `Coding/VRC_*` array; owns a recursive [`Structure`] → [`Parameter`]
//!   → [`Dop`] tree.
//! * [`Dtc`] — one entry of a `DTCs/DTCDOP_*` array.
//! * [`EcuVariantPattern`] — a `Patterns/PAT_*` file.
//! * [`FreezeFrameRecord`] — one entry of a `FreezeFrame/FF_*` array.
//! * [`BasicSettingsFile`] / [`OutputTestsFile`] — a `BS_*` / `OT_*`.
//! * [`RoutingTable`] — a `Routing/<platform>/routing.json`.
//!
//! ## Two on-disk formats
//!
//! These types serialise to **two** wire formats from one definition:
//!
//! * **JSON** — what `mcd-extract` writes, for humans and third-party
//!   consumers.  The shape is exactly what it has always been.
//! * **postcard** — a compact binary form the diagnostics GUI reads at
//!   runtime (built by `pack-data`), for smaller archives and faster loads.
//!
//! postcard is *not self-describing*, so it cannot round-trip an internally
//! tagged enum or an arbitrary `serde_json::Value`.  Three spots therefore
//! carry format-aware `Serialize`/`Deserialize` impls that branch on
//! `Serializer`/`Deserializer` `is_human_readable()`: the [`JsonValue`]
//! newtype, and the [`Dop`] / [`Limit`] enums.  JSON output is byte-identical
//! either way — only the binary path differs.

/// The one mapping from a section file's `(directory, file stem)` to the
/// schema type it must deserialise into.
///
/// `mcd-extract`'s write-time check and `pack-data`'s transcode both go
/// through this, so the producer and the consumer cannot disagree about what
/// a file is. `$with` is invoked as `$with!(Type)` for a recognised file;
/// `$fallback` is the expression for anything else.
#[macro_export]
macro_rules! dispatch_section {
    ($section:expr, $stem:expr, $with:ident, $fallback:expr) => {
        match ($section, $stem) {
            ("PIDs", s) if s.starts_with("MWB_") => $with!(::std::vec::Vec<$crate::DidDef>),
            ("Adapts", s) if s.starts_with("ADP_") => $with!(::std::vec::Vec<$crate::DidDef>),
            ("Coding", s) if s.starts_with("VRC_") => $with!(::std::vec::Vec<$crate::DidDef>),
            ("DTCs", s) if s.starts_with("DTCDOP_") => $with!(::std::vec::Vec<$crate::Dtc>),
            ("FreezeFrame", s) if s.starts_with("FF_") => {
                $with!(::std::vec::Vec<$crate::FreezeFrameRecord>)
            }
            ("Patterns", s) if s.starts_with("PAT_") => $with!($crate::EcuVariantPattern),
            ("BasicSettings", s) if s.starts_with("BS_") => $with!($crate::BasicSettingsFile),
            ("OutputTests", s) if s.starts_with("OT_") => $with!($crate::OutputTestsFile),
            ("Services", s) if s.starts_with("SVC_") => $with!($crate::ServicesFile),
            ("Routing", "routing") => $with!($crate::RoutingTable),
            _ => $fallback,
        }
    };
}

mod dop;
mod hex;
mod json_value;
mod limit;
mod parameter;
mod routing;
mod sections;

pub use dop::{CompuScale, Dop, LeafDop, LinearScale, MuxCase, UnitInfo};
pub use json_value::JsonValue;
pub use limit::{Constraint, Limit, ScaleConstraint};
pub use parameter::{ParamKind, Parameter, Structure};
pub use routing::{
    CanAddresses, DoIpAddressing, LogicalLink, Protocol, RoutingTable, Tp20Addressing,
};
pub use sections::basic_settings::{BasicSettingsFile, Routine};
pub use sections::did::DidDef;
pub use sections::dtc::Dtc;
pub use sections::freezeframe::FreezeFrameRecord;
pub use sections::output_tests::{OutputTest, OutputTestsFile};
pub use sections::pattern::{EcuVariantPattern, PatternMatch};
pub use sections::services::{Addressing, DiagService, ServicesFile};

/// The name to show for a translated MCD object: the ODIS translation when
/// the extract resolved one, else the engineering `long_name`.
pub(crate) fn displayed<'a>(
    translated: &'a Option<String>,
    long: &'a Option<String>,
) -> Option<&'a str> {
    translated
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(long.as_deref())
}

#[cfg(test)]
mod tests;
