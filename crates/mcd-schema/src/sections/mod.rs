//! The per-section file shapes named by [`dispatch_section!`](crate::dispatch_section).

use serde::Deserialize;

pub mod basic_settings;
pub mod did;
pub mod dtc;
pub mod freezeframe;
pub mod output_tests;
pub mod pattern;
pub mod services;

/// JSON `null`/missing → `""` (see [`Dtc::dtc`](dtc::Dtc::dtc)); postcard reads the plain
/// `String` it wrote.
pub(crate) fn de_string_or_null<'de, D>(d: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    if d.is_human_readable() {
        Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
    } else {
        String::deserialize(d)
    }
}
