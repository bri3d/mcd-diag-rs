use serde::{Deserialize, Serialize};

use crate::Structure;

/// Per-EV output-test catalog — the top-level shape of `OT_<ev>`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct OutputTestsFile {
    /// EV short name, e.g. `"EV_SoundActuaGen2AU64X_004"`.
    pub ev_short_name: String,
    /// Human label, copied from the `TAB_IOContrActuaTest` table's `long_name`.
    pub long_name: Option<String>,
    pub tests: Vec<OutputTest>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct OutputTest {
    /// Test name, e.g. `"Actuator for structure-borne sound"`.
    pub name: String,
    /// 16-bit UDS IO-Control identifier (the high 16 bits are 0).
    pub did: u32,
    /// Optional human label from the IO-control-data STRUC `long_name`.
    pub long_name: Option<String>,
    /// Whether the `control_data` structure already embeds the UDS
    /// `controlParameter` byte as its first parameter.  When `true` the
    /// caller must NOT prepend a `0x03` (`shortTermAdjustment`) byte — the
    /// encoded record already begins with the control parameter.  Decided by
    /// the extractor from the object graph (`semantic: CONTROLPARAMETER-ID`).
    #[serde(default)]
    pub embeds_control_parameter: bool,
    /// Request payload schema for the `<control_state>` part of
    /// `0x2F <did> 0x03 <control_state>`.  `None` when the test takes no
    /// control-data record.
    pub control_data: Option<Structure>,
}
