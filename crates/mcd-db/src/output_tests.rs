//! Output Tests — UDS Input/Output Control by Identifier (service `0x2F`,
//! "actuator test") catalog in `OutputTests/<platform>/<bv>/OT_<ev>.json`.
//!
//! Each file collapses the deep MCD schema into a self-contained per-EV
//! record:
//!
//! ```jsonc
//! {
//!   "ev_short_name": "EV_SoundActuaGen2AU64X_004",
//!   "long_name": "IO Control Actuator Test",
//!   "tests": [
//!     {
//!       "name": "Actuator for structure-borne sound",
//!       "did": 852,                              // 0x0354
//!       "long_name": "IO Control Data ...",
//!       "embeds_control_parameter": true,
//!       "control_data": { /* Structure — IO-control-data schema */ }
//!     }
//!   ]
//! }
//! ```
//!
//! Running a test is `2F <did> 03 <encoded control_data>`
//! (`shortTermAdjustment`); returning control to the ECU is `2F <did> 00`.
//!
//! The extractor decides [`OutputTest::embeds_control_parameter`] from the
//! object graph (`semantic: CONTROLPARAMETER-ID`): when `true` the encoded
//! `control_data` record already begins with the UDS `controlParameter`
//! byte, so the caller must NOT prepend its own `0x03`.

use crate::decode::{self, SectionError};
// The on-disk types live in the shared `mcd-schema` crate; re-exported so
// the historical `crate::output_tests::*` paths keep resolving.
pub use crate::model::{OutputTest, OutputTestsFile};

/// Parse `OT_<ev>` bytes that were already read. `label` selects the format
/// by extension (see [`crate::decode`]).
pub fn parse_output_tests(bytes: &[u8], label: &str) -> Result<OutputTestsFile, SectionError> {
    decode::parse(bytes, label)
}
