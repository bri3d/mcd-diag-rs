//! Loader and codec for the decompiled ASAM-2 MCD diagnostic database.
//!
//! `MCD_Data_Output` (a directory tree or packed ZIP from `mcd-extract` /
//! `pack-data`) deserialises into the shared [`mcd_schema`] types, re-exported
//! through [`model`]. Section files are `.json` or `.postcard` — [`decode`]
//! picks by extension. Everything loads on demand through [`index`].

pub mod basic_settings;
pub mod codec;
pub mod decode;
pub mod encode;
pub mod freezeframe;
pub mod index;
pub mod installation;
pub mod model;
pub mod mwb;
pub mod output_tests;
pub mod patterns;
pub mod routing;
pub mod scalar;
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
pub use mwb::Mwb;
pub use output_tests::{OutputTest, OutputTestsFile};
pub use routing::{CanAddresses, RoutingCache, RoutingTable};
pub use source::McdSource;
