//! Loader and codec for the decompiled ASAM-2 MCD diagnostic database.
//!
//! The `MCD_Data_Output` data set is a directory tree (or a packed
//! `MCD_Data_Output.zip`) produced by the `mcd-extract` tool, one sub-tree
//! per platform (`VW37X`, `AU37X`, ...).  Every section — `PIDs/MWB_*`,
//! `Adapts/ADP_*`, `Coding/VRC_*`, `DTCs/DTCDOP_*`, `FreezeFrame/FF_*`,
//! `Patterns/PAT_*`, `BasicSettings/BS_*`, `OutputTests/OT_*` and
//! `Routing/routing.*` — deserialises straight into the shared
//! [`mcd_schema`] types (re-exported through [`model`]).
//!
//! Section files come in two interchangeable forms: JSON (`.json`, what
//! `mcd-extract` writes) and postcard (`.postcard`, the compact binary form
//! `pack-data` builds for the runtime ZIP).  Loaders pick the deserializer by
//! file extension — see [`decode`].
//!
//! Everything is loaded **on demand** per ECU module — the full data set is
//! multi-GB uncompressed.

pub mod adapts;
pub mod basic_settings;
pub mod codec;
pub mod coding;
pub mod decode;
pub mod did_records;
pub mod dtcs;
pub mod encode;
pub mod freezeframe;
pub mod index;
pub mod installation;
pub mod model;
pub mod mwb;
pub mod output_tests;
pub mod patterns;
pub mod routing;
pub mod services;
pub mod source;
pub mod synth;
pub mod topology;

/// Runtime ZIP builder — shared by the `pack-data` binary and the packager GUI.
/// Gated by `tools` because it pulls in `rayon` and `zip` writer machinery.
#[cfg(feature = "tools")]
pub mod pack;

pub use basic_settings::{BasicSettingsFile, Routine};
pub use index::McdIndex;
pub use installation::{InstallationCatalog, InstallationRow, NodeResolver};
pub use model::*;
pub use mwb::{load_mwb_file, Mwb};
pub use output_tests::{OutputTest, OutputTestsFile};
pub use routing::{CanAddresses, RoutingCache, RoutingTable};
pub use source::McdSource;
