//! Application state — the `State` model, the GUI enums, and the run-state
//! types. Messages live in `message`, the reducer in `update`.

use std::collections::BTreeMap;
use std::sync::Arc;

use iced::widget::{combo_box, pane_grid};

use mcd_db::basic_settings::BasicSettingsFile;
use mcd_db::freezeframe::FreezeFrameCatalog;
use mcd_db::index::{BaseVariantIndex, McdIndex};
use mcd_db::installation::{InstallationCatalog, InstallationRow, NodeResolver};
use mcd_db::model::DidDef;
use mcd_db::mwb::Mwb;
use mcd_db::output_tests::OutputTestsFile;
use mcd_db::routing::RoutingCache;
use mcd_db::services::ClearRequest;
use mcd_flash::{ExecOptions, FlashPlan};
use mcd_schema::ServicesFile;

/// STmin the GUI starts with. Modules vary — Simos tolerates 400 µs, the
/// transmission and AWD controllers want 900 µs — so the field is editable.
pub const DEFAULT_STMIN_US: u32 = 300;

/// Lines kept in the log pane — enough to hold a whole flash sequence.
const LOG_LINES: usize = 4000;

// ─── Interface kinds ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InterfaceKind {
    #[default]
    Panda,
    J2534,
    J2534IsoTp,
    DoIp,
    Fake,
}

impl InterfaceKind {
    pub const ALL: [Self; 5] = [
        Self::Panda,
        Self::J2534,
        Self::J2534IsoTp,
        Self::DoIp,
        Self::Fake,
    ];

    /// Whether this interface talks ISO-TP over a CAN bus, so STmin applies.
    pub fn is_can(self) -> bool {
        matches!(self, Self::Panda | Self::J2534 | Self::J2534IsoTp)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Panda => "Panda (USB)",
            Self::J2534 => "J2534 (raw CAN + soft ISO-TP)",
            Self::J2534IsoTp => "J2534 (native ISO 15765)",
            Self::DoIp => "DoIP (Ethernet)",
            Self::Fake => "Fake (fixture file)",
        }
    }
}

/// A DoIP entity found by [`crate::transport::discover_doip`], as shown in the
/// setup panel's pick list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoIpEntity {
    pub host: String,
    pub vin: String,
    pub logical_address: u16,
    /// Local interface address the announcement came back on. A connect binds
    /// it, so a host with several link-local NICs still reaches this entity.
    pub local: Option<std::net::IpAddr>,
}

impl std::fmt::Display for DoIpEntity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let vin = if self.vin.is_empty() {
            "<no VIN>"
        } else {
            &self.vin
        };
        write!(f, "{} — {vin} (0x{:04X})", self.host, self.logical_address)
    }
}

impl std::fmt::Display for InterfaceKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

// ─── Tabs ───────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Identification,
    Dids,
    Dtcs,
    Adaptations,
    Coding,
    BasicSettings,
    OutputTests,
    /// Only offered by the gateway — see [`State::tab_available`].
    InstallationList,
    /// Only offered where the module's service catalog carries the
    /// programming services — see [`State::tab_available`].
    Flash,
}

impl Tab {
    pub const ALL: [Self; 9] = [
        Self::Identification,
        Self::Dids,
        Self::Dtcs,
        Self::Adaptations,
        Self::Coding,
        Self::BasicSettings,
        Self::OutputTests,
        Self::InstallationList,
        Self::Flash,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Identification => "Identification",
            Self::Dids => "DIDs (Measured Values)",
            Self::Dtcs => "DTCs",
            Self::Adaptations => "Adaptations",
            Self::Coding => "Coding",
            Self::BasicSettings => "Basic Settings",
            Self::OutputTests => "Output Tests",
            Self::InstallationList => "Installation List",
            Self::Flash => "Flash",
        }
    }
}

// ─── Record kind ────────────────────────────────────────────────────────────

/// Which catalog a shared Adapt/Coding view, op, or message acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordKind {
    Adapt,
    Coding,
}

impl RecordKind {
    pub fn catalog(self) -> Catalog {
        match self {
            Self::Adapt => Catalog::Adapts,
            Self::Coding => Catalog::Coding,
        }
    }

    /// Human label for log lines and headings.
    pub fn label(self) -> &'static str {
        match self {
            Self::Adapt => "Adaptation",
            Self::Coding => "Coding",
        }
    }

    pub fn reading_status(self) -> Status {
        match self {
            Self::Adapt => Status::READING_ADAPT,
            Self::Coding => Status::READING_CODING,
        }
    }
}

// ─── Browsable catalogs ─────────────────────────────────────────────────────

/// Which browsable catalog a shared list/detail message acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Catalog {
    Dids,
    Adapts,
    Coding,
    BasicSettings,
    OutputTests,
    /// One table, not a list/detail pair — only [`ListTab::filter`] applies.
    Installation,
}

/// The list/detail state every browsable catalog keeps.
#[derive(Default)]
pub struct ListTab {
    /// Substring the list is filtered by.
    pub filter: String,
    /// Identifier of the selected entry — a DID, RID or IO-control id.
    pub selected: Option<u32>,
    /// Rows decoded from the last read.
    pub decoded: Vec<mcd_db::codec::DecodedRow>,
    /// Raw payload of the last read, as received.
    pub raw: Option<Vec<u8>>,
    /// Edited values for the selection's editable parameters, keyed by
    /// parameter index within its structure. Seeded by `prefill_inputs`
    /// (from a read) or `prefill_defaults` (from the database, for
    /// fresh-send requests).
    pub inputs: BTreeMap<usize, String>,
}

impl ListTab {
    /// Point the tab at a new entry, dropping everything read or typed for
    /// the previous one — inputs are keyed by parameter index, so they mean
    /// nothing against a different structure.
    pub fn select(&mut self, id: u32) {
        self.selected = Some(id);
        self.decoded.clear();
        self.raw = None;
        self.inputs.clear();
    }
}

// ─── List / detail split ────────────────────────────────────────────────────

/// Which half of a draggable list/detail split a pane renders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneRole {
    List,
    Detail,
}

/// Drag-resizable list/detail split, shared by every list/detail tab.
///
/// Newtype so [`State`] can still derive `Default` — `pane_grid::State` cannot.
pub struct SplitPanes(pub pane_grid::State<PaneRole>);

impl Default for SplitPanes {
    fn default() -> Self {
        Self(pane_grid::State::with_configuration(
            pane_grid::Configuration::Split {
                axis: pane_grid::Axis::Vertical,
                ratio: 0.42,
                a: Box::new(pane_grid::Configuration::Pane(PaneRole::List)),
                b: Box::new(pane_grid::Configuration::Pane(PaneRole::Detail)),
            },
        ))
    }
}

// ─── DTC status filter ──────────────────────────────────────────────────────

/// Filter for the DTC list, applied to the ISO 14229-1 status byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DtcFilter {
    /// Show every DTC the ECU reported.
    All,
    /// `confirmedDTC` / `testFailed` / `warningIndicatorRequested` set — the
    /// default, so a fresh read shows the faults that matter first.
    #[default]
    ActiveOrMil,
    /// `confirmedDTC` or `testFailed` set — stored, or failing right now.
    Active,
    /// `warningIndicatorRequested` set — the DTC is illuminating the MIL.
    Mil,
}

impl DtcFilter {
    /// `testFailed` — the most recent self-test failed.
    pub const TEST_FAILED: u8 = 0x01;
    /// `pendingDTC` — failed this or the previous cycle, not yet confirmed.
    pub const PENDING: u8 = 0x04;
    /// `confirmedDTC` — the fault is stored in the ECU's fault memory.
    pub const CONFIRMED: u8 = 0x08;
    /// `warningIndicatorRequested` — the DTC is requesting the MIL.
    pub const WARNING_INDICATOR: u8 = 0x80;
    /// A DTC counts as "active" if it is stored or currently failing.
    pub const ACTIVE: u8 = Self::TEST_FAILED | Self::CONFIRMED;

    pub const ALL: [Self; 4] = [Self::All, Self::ActiveOrMil, Self::Active, Self::Mil];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All DTCs",
            Self::ActiveOrMil => "Active or MIL",
            Self::Active => "Active only",
            Self::Mil => "MIL only",
        }
    }

    /// Whether a DTC with the given UDS status byte passes this filter.
    pub fn matches(self, status: u8) -> bool {
        match self {
            Self::All => true,
            Self::Active => status & Self::ACTIVE != 0,
            Self::Mil => status & Self::WARNING_INDICATOR != 0,
            Self::ActiveOrMil => status & (Self::ACTIVE | Self::WARNING_INDICATOR) != 0,
        }
    }
}

impl std::fmt::Display for DtcFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

// ─── Connection metadata ────────────────────────────────────────────────────

/// Result of connecting + reading identification. Owned by the GUI so it
/// survives page transitions.
#[derive(Debug, Default, Clone)]
pub struct EcuSession {
    /// Raw identification key/value pairs (DIDs from `mqb_modules::DATA_RECORDS`).
    pub identification: BTreeMap<String, String>,
    /// Detected EV short name (e.g. `"EV_ECM00CSI01105E907309A_001"`).
    pub detected_ev: Option<String>,
    /// Loaded BV + (optional) EV overlay.
    pub mwb: Option<Arc<Mwb>>,
    /// Loaded DTC table.
    pub dtcs: Option<Arc<Vec<mcd_db::model::Dtc>>>,
    /// Loaded Basic Settings catalog (matched EV file, if available).
    pub basic_settings: Option<Arc<BasicSettingsFile>>,
    /// Loaded Output Tests catalog (matched EV file, if available).
    pub output_tests: Option<Arc<OutputTestsFile>>,
    /// Adaptation records (read via UDS 0x22).
    pub adapts: Option<Arc<Vec<DidDef>>>,
    /// VW Coding records (read via UDS 0x22).
    pub coding: Option<Arc<Vec<DidDef>>>,
    /// Freeze-frame / extended-data schema (UDS 0x19 0x06).
    pub freeze_frames: Option<Arc<FreezeFrameCatalog>>,
    /// The gateway's installation-list tables, when this ECU publishes them.
    /// Empty for every module that isn't a gateway.
    pub installation: Option<Arc<InstallationCatalog>>,
    /// Node → base variant resolver for the connected platform, built from
    /// its routing table. `None` when the platform has no routing table.
    pub node_resolver: Option<Arc<NodeResolver>>,
    /// Fault clears this base variant implements, most-preferred first.
    /// Empty when the data set predates the `Services` section.
    pub clears: Vec<ClearRequest>,
    /// The base variant's whole resolved service catalog — the source of
    /// `clears`, and what a flash encodes each of its requests from.
    pub services: Option<Arc<ServicesFile>>,
}

// ─── State ──────────────────────────────────────────────────────────────────

#[derive(Default)]
pub struct State {
    // Setup form ----------------------------------------------------------
    /// Text-field contents for the manual MCD-root browse flow.  Unused
    /// once a `MCD_Data_Output.zip` is auto-detected next to the exe.
    pub mcd_root_input: String,
    pub index: Option<Arc<McdIndex>>,
    /// Lazy `(platform, BV) → CanAddresses` cache; shared with async ops.
    pub routing: Arc<RoutingCache>,
    pub platforms: Vec<String>,
    pub selected_platform: Option<String>,
    pub base_variants: Vec<String>,
    pub selected_bv: Option<String>,
    /// Type-to-search state for the base-variant combo box; rebuilt by
    /// [`sync_bv_combo`](State::sync_bv_combo) whenever `base_variants` changes.
    pub bv_combo: combo_box::State<String>,

    // Interface
    pub interface_kind: InterfaceKind,
    pub j2534_dll_path: String,
    /// STmin in µs — the gap the tester leaves between the consecutive frames
    /// it transmits, overriding what the ECU asks for in its flow control.
    /// Blank leaves the ECU's value. Applied at connect.
    pub stmin_input: String,
    pub fake_path: String,
    pub doip: DoIpForm,

    /// Live transport session, present once a connect succeeds. Every
    /// subsequent UDS op clones this handle and sends the actor a command
    /// instead of rebuilding the adapter.
    pub session_handle: Option<crate::transport::SessionHandle>,

    /// Fires when the current session's transport actor has fully released
    /// the hardware. A reconnect awaits this so the new `PassThruOpen` can't
    /// race the old `PassThruClose`.
    pub transport_done: Option<tokio::sync::oneshot::Receiver<()>>,

    // Running operation
    pub status: Status,
    pub log: Vec<String>,
    /// Whether the log pane is on screen. Off by default — the lines are still
    /// collected, so showing it reveals the history rather than starting fresh.
    pub show_log: bool,

    // Session data
    pub session: EcuSession,
    pub tab: Tab,

    /// Drag-resizable list/detail split shared by every list/detail tab.
    pub split: SplitPanes,

    // Browsable catalogs — one `ListTab` each; see [`State::catalog`].
    pub dids: ListTab,
    pub adapts: ListTab,
    pub coding: ListTab,
    pub basic_settings: ListTab,
    pub output_tests: ListTab,
    pub installation: ListTab,

    /// Hex repair-shop / workshop code written to DID 0xF198 before a coding
    /// write. Empty = skip the fingerprint write.
    pub workshop_code: String,
    /// Numeric SecurityAccess login code (usually 5 digits) the user types
    /// into the "Log in" field.
    pub login_code: String,
    /// Current SecurityAccess login state — `Active` holds the validated
    /// code, re-applied inside the session of each protected write.
    pub login: LoginState,
    /// A write staged by "Write…" and awaiting the explicit confirmation.
    pub write_confirm: Option<WriteConfirm>,

    pub dtc: DtcTab,

    /// Most recently observed live status of the selected routine.
    pub routine_run_state: RoutineRunState,
    /// When `Some`, the GUI is actively polling this RID at 200 ms.
    pub polling_rid: Option<u32>,

    /// Live lifecycle of the selected output test.
    pub ot_run_state: OutputTestRunState,

    pub install: InstallTab,
    pub flash: FlashTab,
}

/// DoIP fields of the setup panel.
#[derive(Default)]
pub struct DoIpForm {
    /// Entity host — typed, or filled in by picking a discovered entity.
    pub host: String,
    /// Entities from the last UDP discovery sweep.
    pub entities: Vec<DoIpEntity>,
    pub scanning: bool,
}

/// DTC tab state beyond the list itself (which lives in `EcuSession::dtcs`).
#[derive(Default)]
pub struct DtcTab {
    /// Freeze-frame snapshots, keyed by 24-bit DTC.
    pub freeze_frames: BTreeMap<u32, FreezeFrameSnapshot>,
    /// Status filter applied to the list view.
    pub filter: DtcFilter,
    /// Index into [`EcuSession::clears`] of a functional clear awaiting
    /// confirmation.
    pub clear_confirm: Option<usize>,
}

/// Installation List tab state.
#[derive(Default)]
pub struct InstallTab {
    /// Raw `0x22` payloads from the last read, keyed by DID.
    pub raw: BTreeMap<u16, Vec<u8>>,
    /// Joined rows, one per node, rebuilt after each read.
    pub rows: Vec<InstallationRow>,
    /// Show every node the database knows, not just the installed ones.
    pub show_all: bool,
}

/// Flash tab state.
#[derive(Default)]
pub struct FlashTab {
    /// Path of the picked FRF / ODX.
    pub file: String,
    /// Containers parsed out of that file, one per ODX-F container. An FRF
    /// usually carries exactly one.
    pub candidates: Vec<FlashCandidate>,
    /// Index into `candidates` of the container to flash.
    pub selected: Option<usize>,
    /// Why the last pick produced no usable container.
    pub load_error: Option<String>,
    /// True while the picked file is being decrypted and parsed.
    pub loading: bool,
    /// The [`ExecOptions`] gates the tab exposes.
    pub options: FlashOptions,
    /// Set by "Flash…"; the confirm button is what starts the run.
    pub confirm: bool,
    /// Live progress of the running (or last) flash.
    pub run: FlashRunState,
}

/// One ODX-F flash container found in the picked file, reduced to its plan.
#[derive(Debug, Clone)]
pub struct FlashCandidate {
    /// Where it came from: the ODX entry's name inside the FRF, or the file
    /// name when an ODX was picked directly.
    pub source: String,
    pub plan: FlashPlan,
}

/// [`ExecOptions`] as-is plus the SecurityAccess level as typed hex, kept
/// separately so an unparseable entry can be reported.
#[derive(Debug, Clone)]
pub struct FlashOptions {
    pub exec: ExecOptions,
    /// `SecurityAccess` requestSeed level, as typed, in hex.
    pub security_level: String,
}

impl Default for FlashOptions {
    fn default() -> Self {
        let exec = ExecOptions::default();
        Self {
            security_level: format!("{:02X}", exec.security_level),
            exec,
        }
    }
}

impl FlashOptions {
    /// The typed security level, or `None` when the field is not hex.
    pub fn parsed_security_level(&self) -> Option<u8> {
        u8::from_str_radix(self.security_level.trim().trim_start_matches("0x"), 16).ok()
    }

    /// The executor options these describe. An unparseable level falls back
    /// to the default; the view refuses the flash in that case, so this only
    /// keeps the request preview honest.
    pub fn to_exec(&self) -> ExecOptions {
        ExecOptions {
            security_level: self
                .parsed_security_level()
                .unwrap_or(self.exec.security_level),
            ..self.exec.clone()
        }
    }
}

/// One of the executor's safety gates, as a checkbox on the Flash tab.
///
/// Each variant names its label and the [`ExecOptions`] flag it drives, so
/// adding a gate is one variant plus two match arms — the tab renders
/// [`ALL`](FlashGate::ALL) and the reducer writes through `flag_mut`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashGate {
    /// Read each `EXPECTED-IDENT` off the ECU and refuse a mismatch.
    Idents,
    /// Run `checkProgrammingPreconditions` before the first block.
    Preconditions,
    /// Run `checkProgrammingDependencies` after the last one.
    Dependencies,
    /// Switch DTC storing and the other modules' transmitters off for the
    /// flash, bus-wide, and back on afterwards.
    QuietTheBus,
    /// Send OBD-II mode `$04` and re-check when the readiness code is the
    /// ECU's only unfulfilled precondition.
    ClearEmissionDtcs,
    /// `ECUReset` hardReset once the blocks are written and checked.
    ResetAfter,
}

impl FlashGate {
    pub const ALL: [Self; 6] = [
        Self::Idents,
        Self::Preconditions,
        Self::Dependencies,
        Self::QuietTheBus,
        Self::ClearEmissionDtcs,
        Self::ResetAfter,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Idents => "Check EXPECTED-IDENTs before programming",
            Self::Preconditions => "Run checkProgrammingPreconditions",
            Self::Dependencies => "Run checkProgrammingDependencies",
            Self::QuietTheBus => {
                "Quiet the bus while programming (ControlDTCSetting / CommunicationControl)"
            }
            Self::ClearEmissionDtcs => {
                "Clear emission DTCs (OBD $04) if the readiness code blocks programming"
            }
            Self::ResetAfter => "Reset the module when the flash finishes",
        }
    }

    pub fn flag(self, o: &ExecOptions) -> bool {
        match self {
            Self::Idents => o.check_idents,
            Self::Preconditions => o.check_preconditions,
            Self::Dependencies => o.check_dependencies,
            Self::QuietTheBus => o.quiet_the_bus,
            Self::ClearEmissionDtcs => o.clear_emission_dtcs,
            Self::ResetAfter => o.reset_after,
        }
    }

    pub fn flag_mut(self, o: &mut ExecOptions) -> &mut bool {
        match self {
            Self::Idents => &mut o.check_idents,
            Self::Preconditions => &mut o.check_preconditions,
            Self::Dependencies => &mut o.check_dependencies,
            Self::QuietTheBus => &mut o.quiet_the_bus,
            Self::ClearEmissionDtcs => &mut o.clear_emission_dtcs,
            Self::ResetAfter => &mut o.reset_after,
        }
    }
}

/// Lifecycle of a flash run in the GUI.
#[derive(Debug, Default, Clone)]
pub enum FlashRunState {
    /// Nothing has been flashed this session.
    #[default]
    Idle,
    /// The plan is on the wire. `phase` is the last progress report as text;
    /// `sent`/`total` track the block currently transferring.
    Running {
        phase: String,
        sent: usize,
        total: usize,
    },
    /// The whole plan completed.
    Complete,
    /// The run stopped. The message is in `state.log` too, and the ECU may be
    /// left partly programmed.
    Error(String),
}

impl FlashRunState {
    pub fn is_running(&self) -> bool {
        matches!(self, Self::Running { .. })
    }

    pub fn label(&self) -> String {
        match self {
            Self::Idle => "Idle".into(),
            Self::Running { phase, .. } => phase.clone(),
            Self::Complete => "Complete — the ECU is programmed".into(),
            Self::Error(e) => format!("Failed: {e}"),
        }
    }

    /// Fraction of the transferring block already sent, for the progress bar.
    /// `None` outside a transfer, where there is nothing to measure.
    pub fn fraction(&self) -> Option<f32> {
        match self {
            Self::Running { sent, total, .. } if *total > 0 => Some(*sent as f32 / *total as f32),
            _ => None,
        }
    }
}

/// One decoded extended-data record returned by UDS 0x19 0x06 for a single DTC.
#[derive(Debug, Default, Clone)]
pub struct FreezeFrameSnapshot {
    /// Raw payload bytes (after the 3-byte DTC echo + status byte).
    pub raw: Vec<u8>,
    /// Decoded entries, one per snapshot record found in the response.
    pub records: Vec<FreezeFrameRecordRows>,
    /// Error from the last fetch attempt, if any.
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FreezeFrameRecordRows {
    pub record_id: u32,
    pub name: String,
    pub rows: Vec<mcd_db::codec::DecodedRow>,
}

/// High-level lifecycle of a Basic-Settings routine in the GUI.
#[derive(Debug, Default, Clone)]
pub enum RoutineRunState {
    /// No interaction yet.
    #[default]
    Idle,
    /// `routine_control(Start)` is in flight.
    Starting,
    /// Successfully started; we are polling the status until terminal.
    Running,
    /// The routine reported a terminal status (completed / stopped / failed).
    Finished(String),
    /// User pressed Stop or an error caused us to abort.
    Stopped,
    /// Last operation failed; message is in `state.log` too.
    Error(String),
}

impl RoutineRunState {
    pub fn label(&self) -> String {
        match self {
            Self::Idle => "Idle".into(),
            Self::Starting => "Starting…".into(),
            Self::Running => "Running (polling)".into(),
            Self::Finished(s) => format!("Finished — {s}"),
            Self::Stopped => "Stopped".into(),
            Self::Error(e) => format!("Error: {e}"),
        }
    }
}

/// Lifecycle of an Output Test (UDS 0x2F) in the GUI.
///
/// Output tests are fire-and-forget — no results poll — so `Running` simply
/// means the ECU accepted the `shortTermAdjustment` request and is holding
/// the actuator until `returnControlToECU`.
#[derive(Debug, Default, Clone)]
pub enum OutputTestRunState {
    /// No interaction yet.
    #[default]
    Idle,
    /// The `shortTermAdjustment` request is in flight.
    Starting,
    /// The ECU accepted the test and is driving the actuator.
    Running,
    /// The `returnControlToECU` request is in flight.
    Stopping,
    /// Control was handed back to the ECU.
    Stopped,
    /// The last operation failed; the message is in `state.log` too.
    Error(String),
}

impl OutputTestRunState {
    pub fn label(&self) -> String {
        match self {
            Self::Idle => "Idle".into(),
            Self::Starting => "Starting…".into(),
            Self::Running => "Running — actuator driven by tester".into(),
            Self::Stopping => "Returning control to ECU…".into(),
            Self::Stopped => "Stopped — control returned to ECU".into(),
            Self::Error(e) => format!("Error: {e}"),
        }
    }
    /// Whether a 0x2F request is currently on the wire.
    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Starting | Self::Stopping)
    }
}

/// SecurityAccess "login" state for adaptation/coding/basic-settings writes.
#[derive(Debug, Default, Clone)]
pub enum LoginState {
    /// Not logged in — protected writes will likely return NRC 0x33.
    #[default]
    Idle,
    /// The 0x27 handshake succeeded for this numeric code; it is re-sent
    /// inside the session of every subsequent protected write.
    Active(u32),
    /// The last login attempt failed; message also in `state.log`.
    Failed(String),
}

impl LoginState {
    /// The validated login code, when logged in — `None` otherwise.
    pub fn code(&self) -> Option<u32> {
        match self {
            Self::Active(c) => Some(*c),
            _ => None,
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Idle => "not logged in".into(),
            Self::Active(c) => format!("logged in — code {c}"),
            Self::Failed(e) => format!("login failed: {e}"),
        }
    }
}

/// A record write encoded by "Write…" and awaiting the user's confirmation.
#[derive(Debug, Clone)]
pub struct WriteConfirm {
    pub kind: RecordKind,
    /// Record DID to write (UDS 0x2E).
    pub did: u32,
    /// Encoded record payload.
    pub bytes: Vec<u8>,
    /// Prelude `(DID, data)` writes sent first, in order — the programmingDate
    /// (0xF199) and workshop code (0xF198). Empty = none.
    pub fingerprint: Vec<(u16, Vec<u8>)>,
    /// SecurityAccess login code re-applied in-session before the write —
    /// `Some` when logged in (see [`LoginState`]).
    pub login: Option<u32>,
}

impl State {
    /// Drop everything that belongs to the previously connected module.
    /// User preferences (filters, the show-all toggle, flash options and the
    /// picked flashware path) survive.
    pub fn reset_module_state(&mut self) {
        for tab in [
            &mut self.dids,
            &mut self.adapts,
            &mut self.coding,
            &mut self.basic_settings,
            &mut self.output_tests,
            &mut self.installation,
        ] {
            *tab = ListTab::default();
        }
        self.login = LoginState::Idle;
        self.write_confirm = None;
        self.dtc = DtcTab {
            filter: self.dtc.filter,
            ..Default::default()
        };
        self.routine_run_state = RoutineRunState::default();
        self.polling_rid = None;
        self.ot_run_state = OutputTestRunState::default();
        self.install = InstallTab {
            show_all: self.install.show_all,
            ..Default::default()
        };
        self.flash = FlashTab {
            file: std::mem::take(&mut self.flash.file),
            options: std::mem::take(&mut self.flash.options),
            ..Default::default()
        };
    }

    /// The live session handle, or log `"<what>: not connected"` and `None`.
    pub fn handle_or_log(&mut self, what: &str) -> Option<crate::transport::SessionHandle> {
        let handle = self.session_handle.clone();
        if handle.is_none() {
            self.log(format!("{what}: not connected"));
        }
        handle
    }

    /// Switch platform: rebuild the base-variant list and pick its default.
    pub fn set_platform(&mut self, platform: String) {
        self.base_variants = self
            .index
            .as_ref()
            .and_then(|idx| idx.platforms.get(&platform))
            .map(|pf| pf.base_variants.keys().cloned().collect())
            .unwrap_or_default();
        self.selected_platform = Some(platform);
        self.selected_bv = default_base_variant(&self.base_variants);
        self.sync_bv_combo();
    }

    /// Select an entry in a catalog, seeding whatever that catalog's detail
    /// pane needs. Fresh-send requests (Basic Settings, Output Tests) start
    /// from the database defaults rather than blank.
    pub fn select_entry(&mut self, which: Catalog, id: u32) {
        self.catalog_mut(which).select(id);
        match which {
            // A record write is staged against one selection.
            Catalog::Adapts | Catalog::Coding => self.write_confirm = None,
            Catalog::BasicSettings => {
                self.basic_settings.inputs = self
                    .selected_routine_def()
                    .and_then(|r| r.request.as_ref())
                    .map(mcd_db::encode::prefill_defaults)
                    .unwrap_or_default();
                // A poll in flight keeps its lifecycle.
                if self.polling_rid.is_none() {
                    self.routine_run_state = RoutineRunState::Idle;
                }
            }
            Catalog::OutputTests => {
                self.output_tests.inputs = self
                    .selected_test_def()
                    .and_then(|t| t.control_data.as_ref())
                    .map(mcd_db::encode::prefill_defaults)
                    .unwrap_or_default();
                self.ot_run_state = OutputTestRunState::Idle;
            }
            Catalog::Dids | Catalog::Installation => {}
        }
    }

    /// The initial application state: [`Default`] with the workshop-code field
    /// pre-seeded ([`crate::fingerprint::DEFAULT_WORKSHOP_CODE`]) so the
    /// fingerprint write works without the user configuring anything.
    pub fn initial() -> Self {
        Self {
            workshop_code: crate::fingerprint::DEFAULT_WORKSHOP_CODE.to_string(),
            stmin_input: DEFAULT_STMIN_US.to_string(),
            ..Self::default()
        }
    }

    pub fn log(&mut self, msg: impl Into<String>) {
        let line = msg.into();
        tracing::info!("{line}");
        self.push_log(line);
    }

    /// Append without emitting a `tracing` event: the protocol trace arrives
    /// *from* `tracing` and must not be published back to it.
    pub fn push_log(&mut self, line: String) {
        self.log.push(line);
        if self.log.len() > LOG_LINES {
            let drop = self.log.len() - LOG_LINES;
            self.log.drain(0..drop);
        }
    }

    /// Rebuild the base-variant combo box from the current `base_variants`.
    /// Call after every assignment to `base_variants`.
    pub fn sync_bv_combo(&mut self) {
        self.bv_combo = combo_box::State::new(self.base_variants.clone());
    }

    /// The STmin override to open the transport with, `None` to leave the
    /// ECU's own value. Unparseable text reads as blank.
    pub fn stmin_us(&self) -> Option<u32> {
        if !self.interface_kind.is_can() {
            return None;
        }
        self.stmin_input.trim().parse().ok()
    }

    pub fn current_bv(&self) -> Option<&BaseVariantIndex> {
        let idx = self.index.as_ref()?;
        let platform = self.selected_platform.as_deref()?;
        let bv = self.selected_bv.as_deref()?;
        idx.base_variant(platform, bv)
    }

    /// Whether the loaded data source is a packed ZIP archive.  When true the
    /// setup panel hides the MCD-root browse row — the data was found
    /// automatically next to the executable.
    pub fn data_from_zip(&self) -> bool {
        self.index.as_ref().is_some_and(|i| i.source.is_zip())
    }

    /// Short label for the loaded data source (a ZIP path or a directory).
    pub fn data_label(&self) -> String {
        self.index
            .as_ref()
            .map(|i| i.source.describe())
            .unwrap_or_default()
    }

    pub fn selected_routine_def(&self) -> Option<&mcd_db::basic_settings::Routine> {
        let bs = self.session.basic_settings.as_ref()?;
        let rid = self.basic_settings.selected?;
        bs.routines.iter().find(|r| r.rid == rid)
    }

    /// The flash container the user picked, if any.
    pub fn selected_flash_candidate(&self) -> Option<&FlashCandidate> {
        self.flash.candidates.get(self.flash.selected?)
    }

    pub fn selected_test_def(&self) -> Option<&mcd_db::output_tests::OutputTest> {
        let ot = self.session.output_tests.as_ref()?;
        let did = self.output_tests.selected?;
        ot.tests.iter().find(|t| t.did == did)
    }

    /// The list/detail state of one catalog.
    pub fn catalog(&self, which: Catalog) -> &ListTab {
        match which {
            Catalog::Dids => &self.dids,
            Catalog::Adapts => &self.adapts,
            Catalog::Coding => &self.coding,
            Catalog::BasicSettings => &self.basic_settings,
            Catalog::OutputTests => &self.output_tests,
            Catalog::Installation => &self.installation,
        }
    }

    pub fn catalog_mut(&mut self, which: Catalog) -> &mut ListTab {
        match which {
            Catalog::Dids => &mut self.dids,
            Catalog::Adapts => &mut self.adapts,
            Catalog::Coding => &mut self.coding,
            Catalog::BasicSettings => &mut self.basic_settings,
            Catalog::OutputTests => &mut self.output_tests,
            Catalog::Installation => &mut self.installation,
        }
    }

    /// The record definitions of one record catalog, if loaded.
    pub fn records(&self, kind: RecordKind) -> Option<&[DidDef]> {
        let records = match kind {
            RecordKind::Adapt => self.session.adapts.as_ref()?,
            RecordKind::Coding => self.session.coding.as_ref()?,
        };
        Some(records.as_slice())
    }

    /// Look up a record definition by DID in the given catalog.
    pub fn record_def(&self, kind: RecordKind, did: u32) -> Option<&DidDef> {
        self.records(kind)?.iter().find(|d| d.did == did)
    }

    /// Whether a tab has anything to show for the connected ECU. The
    /// installation list is a gateway-only view, so it is hidden entirely on
    /// every other module rather than shown empty.
    pub fn tab_available(&self, tab: Tab) -> bool {
        match tab {
            Tab::InstallationList => self
                .session
                .installation
                .as_ref()
                .is_some_and(|c| !c.is_empty()),
            // A flash is encoded entirely from the module's own service
            // catalog, so a module whose catalog lacks the programming
            // services cannot be flashed and is not offered the tab.
            Tab::Flash => self
                .session
                .services
                .as_ref()
                .is_some_and(|s| mcd_flash::supports_programming(s)),
            _ => true,
        }
    }

    /// Re-join the last installation-list read against the catalog. Called
    /// after a read completes.
    pub fn rebuild_install_rows(&mut self) {
        self.install.rows = match self.session.installation.as_ref() {
            Some(catalog) => catalog.join(&self.install.raw, self.session.node_resolver.as_deref()),
            None => Vec::new(),
        };
    }

    pub fn can_connect(&self) -> bool {
        self.index.is_some()
            && self.selected_platform.is_some()
            && self.selected_bv.is_some()
            && match self.interface_kind {
                // The only two kinds needing an address of their own.
                InterfaceKind::Fake => !self.fake_path.trim().is_empty(),
                InterfaceKind::DoIp => !self.doip.host.trim().is_empty(),
                _ => true,
            }
            && !self.status.is_busy()
    }
}

/// What the status bar shows, and whether a UDS operation is on the wire.
///
/// Every in-flight operation is one `Busy` carrying its own label, so
/// [`is_busy`](Status::is_busy) cannot fall out of step with the variant list
/// — adding an operation is one associated constant below.
#[derive(Debug, Default, Clone)]
pub enum Status {
    #[default]
    Idle,
    Connected,
    Busy(&'static str),
    Error(String),
}

impl Status {
    pub const CONNECTING: Status = Status::Busy("Connecting…");
    pub const READING_DID: Status = Status::Busy("Reading DID…");
    pub const READING_DTCS: Status = Status::Busy("Reading DTCs…");
    pub const CLEARING_DTCS: Status = Status::Busy("Clearing DTCs…");
    pub const READING_ADAPT: Status = Status::Busy("Reading Adaptation…");
    pub const READING_CODING: Status = Status::Busy("Reading Coding…");
    pub const READING_FREEZE_FRAME: Status = Status::Busy("Reading Freeze Frame…");
    pub const READING_INSTALLATION_LIST: Status = Status::Busy("Reading installation list…");
    pub const WRITING_RECORD: Status = Status::Busy("Writing…");
    pub const LOGGING_IN: Status = Status::Busy("Security login…");
    pub const FLASHING: Status = Status::Busy("Flashing…");

    /// Whether a UDS operation is in flight — gates action buttons so the
    /// user cannot queue a second request while one is on the wire.
    pub fn is_busy(&self) -> bool {
        matches!(self, Status::Busy(_))
    }

    pub fn label(&self) -> String {
        match self {
            Status::Idle => "Idle".into(),
            Status::Connected => "Connected".into(),
            Status::Busy(what) => (*what).to_string(),
            Status::Error(e) => format!("Error: {e}"),
        }
    }
}

/// Pre-select the gateway (UDS flavour first — the KWP sibling is a routing
/// stub): it publishes the whole-vehicle installation list.
pub fn default_base_variant(base_variants: &[String]) -> Option<String> {
    let gateway = |b: &&String| b.starts_with("BV_Gatew");
    base_variants
        .iter()
        .find(|b| *b == "BV_GatewUDS")
        .or_else(|| {
            base_variants
                .iter()
                .find(|b| gateway(b) && b.ends_with("UDS"))
        })
        .or_else(|| base_variants.iter().find(gateway))
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::default_base_variant;

    fn bvs(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn prefers_the_uds_gateway() {
        let list = bvs(&["BV_BrakeBoostUDS", "BV_GatewKWP2000CAN20", "BV_GatewUDS"]);
        assert_eq!(
            default_base_variant(&list).as_deref(),
            Some("BV_GatewUDS"),
            "the KWP stub must not win over the UDS gateway"
        );
    }

    #[test]
    fn falls_back_to_any_gateway_then_to_nothing() {
        assert_eq!(
            default_base_variant(&bvs(&["BV_GatewMQBEvoUDS", "BV_EnginContrModul1UDS"])).as_deref(),
            Some("BV_GatewMQBEvoUDS")
        );
        assert_eq!(
            default_base_variant(&bvs(&["BV_GatewKWP2000CAN20"])).as_deref(),
            Some("BV_GatewKWP2000CAN20")
        );
        assert_eq!(default_base_variant(&bvs(&["BV_BrakeBoostUDS"])), None);
    }
}
