//! `OutputTests/<platform>/<bv>/OT_<ev>` loader (UDS `0x2F`) — see
//! [`mcd_schema::OutputTestsFile`]. Run is `2F <did> 03 <control_data>`,
//! stop `2F <did> 00`; when [`OutputTest::embeds_control_parameter`] the
//! encoded record already starts with the `03`, so do not prepend it.

pub use crate::model::{OutputTest, OutputTestsFile};
