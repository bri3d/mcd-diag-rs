//! Per-feature tab modules. Each owns its tab's view, async ops, and result
//! handlers: the `update` reducer routes messages into these modules, and
//! the `view` shell calls each module's `view`.

pub mod basic_settings;
pub mod dids;
pub mod dtcs;
pub mod flash;
pub mod identification;
pub mod installation;
pub mod output_tests;
pub mod records;
