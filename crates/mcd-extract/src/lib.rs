//! High-level extraction: project loading, the `parse_dop` MCD-graph
//! normalizer, and the per-section builders (MWB, Adaptations, Coding, DTCs,
//! Freeze Frames, ECU-variant Patterns, Routing, Basic Settings, Output
//! Tests).
//!
//! Extraction is planned and run at the granularity of one ECU variant: call
//! [`plan_base_variant`] to enumerate a base variant's [`VariantJob`]s, then
//! run the per-section `extract_*` functions on each job — trivially parallel.

mod basic_settings;
mod dtc;
mod error;
mod extract_all;
mod freezeframe;
mod layer_stack;
mod output_tests;
mod parse_dop;
mod patterns;
mod project;
mod routing;
mod services;
mod table_refs;
mod table_service;
mod translations;
mod traverse;

pub use extract_all::{run_extract, ExtractOptions, ExtractPhase, ExtractStats, ProgressFn};

pub use error::{ExtractError, Result};
pub use parse_dop::parse_dop;
pub use project::Project;
pub use translations::{apply_translated_names, Translations};
pub use traverse::{plan_base_variant, protocol_layer_data, SectionFile, VariantJob};

pub use table_service::{TableSection, ADAPTATIONS, CODING, MWB};

/// Extract the Basic Settings routines of one variant.
pub use basic_settings::extract_variant as extract_basic_settings;
/// Extract every DTC-DOP of one variant.
pub use dtc::extract_variant as extract_dtcs;
/// Extract the Freeze Frame definitions of one variant.
pub use freezeframe::extract_variant as extract_freezeframes;
/// Extract the Output Tests of one variant.
pub use output_tests::extract_variant as extract_output_tests;
/// Extract the matching patterns of one ECU variant.
pub use patterns::extract_variant as extract_patterns;
/// Extract a platform's vehicle-information logical links, keyed by base variant.
pub use routing::extract_logical_links;
/// Extract the CAN routing addresses of one base variant.
pub use routing::{extract_doip_tester, extract_routing, RoutingEntry};
/// Extract one base variant's semantic-tagged diagnostic services.
pub use services::extract_variant as extract_services;
/// Extract one table section (MWB / Adaptations / Coding) for one variant.
pub use table_service::extract_variant as extract_table_section;
