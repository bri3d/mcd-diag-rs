//! GUI messages and the async-op result payloads they carry.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use iced::widget::pane_grid;

use mcd_db::basic_settings::BasicSettingsFile;
use mcd_db::freezeframe::FreezeFrameCatalog;
use mcd_db::index::McdIndex;
use mcd_db::installation::{InstallationCatalog, NodeResolver};
use mcd_db::model::DidDef;
use mcd_db::mwb::Mwb;
use mcd_db::output_tests::OutputTestsFile;
use mcd_db::services::ClearRequest;
use mcd_flash::Progress;
use mcd_schema::ServicesFile;

use crate::state::{
    DoIpEntity, DtcFilter, FlashCandidate, FlashGate, InterfaceKind, RecordKind, Tab,
};

#[derive(Debug, Clone)]
pub enum Message {
    McdRootChanged(String),
    BrowseMcdRoot,
    McdRootPicked(Option<PathBuf>),
    IndexLoaded(Result<Arc<McdIndex>, String>),

    PlatformChosen(String),
    BvChosen(String),

    InterfaceKindChanged(InterfaceKind),
    J2534DllChanged(String),
    StminChanged(String),
    FakePathChanged(String),
    BrowseFakePath,
    FakePathPicked(Option<PathBuf>),
    DoIpHostChanged(String),
    DiscoverDoIp,
    DoIpDiscovered(Result<Vec<DoIpEntity>, String>),
    DoIpEntityChosen(DoIpEntity),

    Connect,
    ConnectResult(Result<ConnectOutcome, String>),

    TabChanged(Tab),

    /// The list/detail split divider was dragged.
    PaneResized(pane_grid::ResizeEvent),

    DidSelected(u16),
    ReadDid(u16),
    DidReadResult(Result<DidReadOutcome, String>),

    ReadDtcs,
    DtcReadResult(Result<Vec<RawDtcEntry>, String>),
    DtcFilterChanged(DtcFilter),
    /// Run the fault clear at this index of `EcuSession::clears`.
    ClearDtcs(usize),
    /// Stage a functional clear for confirmation — it clears every module on
    /// the bus.
    StageClearDtcs(usize),
    CancelClearDtcs,
    /// `Ok` names the clear that ran; `reconnect` is set when it went out on
    /// its own connection and the session must be re-established.
    ClearDtcsResult {
        result: Result<String, String>,
        reconnect: bool,
    },

    DidFilterChanged(String),

    AdaptFilterChanged(String),
    AdaptSelected(u32),
    ReadAdapt(u32),
    AdaptReadResult(Result<RecordReadOutcome, String>),

    CodingFilterChanged(String),
    CodingSelected(u32),
    ReadCoding(u32),
    CodingReadResult(Result<RecordReadOutcome, String>),

    // ── SecurityAccess login ──
    /// The numeric SecurityAccess login-code field changed.
    LoginCodeChanged(String),
    /// "Log in" pressed — run the 0x27 seed/key handshake.
    SecurityLogin,
    /// Result of the standalone login handshake; `code` is the code tried.
    SecurityLoginResult {
        code: u32,
        result: Result<(), String>,
    },

    // ── Adapt / Coding write ──
    /// A record's `VALUE` parameter input field changed.
    RecordInputChanged {
        kind: RecordKind,
        param_index: usize,
        value: String,
    },
    /// The workshop / repair-shop code (DID 0xF198) hex field changed.
    WorkshopCodeChanged(String),
    /// "Write…" pressed — encode the edits and stage them for confirmation.
    WriteRecord(RecordKind),
    /// "Confirm write" pressed — send the staged write to the ECU.
    ConfirmWriteRecord,
    /// "Cancel" pressed — discard the staged write.
    CancelWriteRecord,
    WriteRecordResult {
        kind: RecordKind,
        did: u32,
        result: Result<(), String>,
    },

    FetchFreezeFrame(u32),
    FreezeFrameResult {
        dtc_24: u32,
        result: Result<Vec<u8>, String>,
    },

    BsFilterChanged(String),
    RoutineSelected(u32),
    /// A `VALUE` request parameter's input field changed.
    RoutineInputChanged {
        param_index: usize,
        value: String,
    },
    StartRoutine(u32),
    StopRoutine(u32),
    /// Subscription tick — polls the basic-setting status if `polling_rid` is set.
    PollRoutineTick,
    RoutineStartResult(Result<Option<Vec<u8>>, String>),
    RoutineStopResult(Result<(), String>),
    RoutineResultsTick(Result<Option<Vec<u8>>, String>),

    // ── Output Tests ──
    OtFilterChanged(String),
    OutputTestSelected(u32),
    /// An IO-control-data parameter's input field changed.
    OtInputChanged {
        param_index: usize,
        value: String,
    },
    /// "Run" pressed — encode the IO-control-data and send 0x2F …03.
    RunOutputTest(u32),
    /// "Stop" pressed — send 0x2F …00 (returnControlToECU).
    StopOutputTest(u32),
    OutputTestRunResult(Result<Vec<u8>, String>),
    OutputTestStopResult(Result<Vec<u8>, String>),

    // ── Installation list (gateway) ──
    /// "Read installation list" pressed — read every `LIST_DIDS` entry.
    ReadInstallationList,
    /// DID → raw `0x22` payload; DIDs the ECU refused are simply absent.
    InstallationListResult(Result<BTreeMap<u16, Vec<u8>>, String>),
    /// Show every node the database knows, not just the installed ones.
    InstallShowAllToggled(bool),
    InstallFilterChanged(String),
    /// A row's "Connect" pressed — switch the selected base variant to the
    /// module that node names and reconnect to it.
    ConnectToBaseVariant(String),

    // ── Flash ──
    /// "Pick FRF / ODX…" pressed.
    BrowseFlashFile,
    FlashFilePicked(Option<PathBuf>),
    /// The picked file, decrypted and parsed into flash containers.
    FlashContainersLoaded(Result<Vec<FlashCandidate>, String>),
    /// A container row was clicked — index into `State::flash_candidates`.
    FlashCandidateChosen(usize),
    /// One of the executor's safety gates was toggled.
    FlashGateToggled(FlashGate, bool),
    /// The SecurityAccess level hex field changed.
    FlashSecurityLevelChanged(String),
    /// "Flash…" pressed — stage the run for confirmation.
    StageFlash,
    CancelFlash,
    /// "Confirm flash" pressed — send the plan to the ECU.
    ConfirmFlash,
    /// One progress report from the running flash.
    FlashProgress(Progress),
    /// The flash finished, one way or the other.
    FlashDone(Result<(), String>),

    ClearLog,
    /// One line from the protocol trace — a PDU, or an `mcd_flash` event.
    Trace(String),
    /// The "Protocol log" checkbox.
    TraceToggled(bool),
}

/// Result of connecting + reading identification, plus the MCD database
/// files loaded for the detected variant.
#[derive(Debug, Clone)]
pub struct ConnectOutcome {
    pub identification: BTreeMap<String, String>,
    pub detected_ev: Option<String>,
    pub mwb: Arc<Mwb>,
    pub basic_settings: Option<Arc<BasicSettingsFile>>,
    pub output_tests: Option<Arc<OutputTestsFile>>,
    pub adapts: Option<Arc<Vec<DidDef>>>,
    pub coding: Option<Arc<Vec<DidDef>>>,
    pub freeze_frames: Option<Arc<FreezeFrameCatalog>>,
    pub installation: Option<Arc<InstallationCatalog>>,
    pub node_resolver: Option<Arc<NodeResolver>>,
    pub clears: Vec<ClearRequest>,
    pub services: Option<Arc<ServicesFile>>,
}

#[derive(Debug, Clone)]
pub struct DidReadOutcome {
    pub did: u16,
    pub raw: Vec<u8>,
}

/// Result of an Adapt / Coding read. `did` routes the response back to the
/// right table.
#[derive(Debug, Clone)]
pub struct RecordReadOutcome {
    pub did: u32,
    pub raw: Vec<u8>,
}

/// One DTC entry as read from UDS 0x19 0x02 (3-byte DTC + status byte).
#[derive(Debug, Clone)]
pub struct RawDtcEntry {
    pub dtc_24: u32,
    pub status: u8,
}
