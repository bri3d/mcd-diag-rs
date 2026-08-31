//! The programming sequence's requests, built from a plan and the ECU's
//! services.
//!
//! Every request is encoded from the MCD service definition; this module only
//! decides which service to use and supplies the values the database leaves
//! open. Those values come from the flash container — the ALFID widths, the
//! block address, the announced size, the dataFormatIdentifier, the check
//! record — so nothing here is per-module knowledge.

use mcd_schema::{Addressing, DiagService, Dop, ServicesFile, Structure};

use crate::error::FlashError;
use crate::exec::ExecOptions;
use crate::plan::{FlashPlan, FlashStep};
use crate::request::RequestBuilder;

type Result<T> = std::result::Result<T, FlashError>;

/// MCD parameter short names this module fills in.
mod param {
    pub const ADDRESS: &str = "Param_MemorAddre";
    pub const SIZE: &str = "Param_MemorSize";
    pub const ADDRESS_FORMAT: &str = "Param_AddreFormaIdent";
    pub const LENGTH_FORMAT: &str = "Param_LengtFormaIdent";
    pub const CHECK: &str = "Param_Check";
    pub const COMPRESSION: &str = "Param_ComprMetho";
    pub const ENCRYPTION: &str = "Param_EncryMetho";
    pub const SECURITY_LEVEL: &str = "Param_SecurAccesType";
    pub const SECURITY_KEY: &str = "Param_SecurAccesKey";
    pub const BLOCK_SEQUENCE_COUNTER: &str = "Param_BlockSequeCount";
    pub const TRANSFER_RECORD: &str = "Param_TransRequeParamRecor";
    pub const RECORD_DATA_IDENTIFIER: &str = "Param_RecorDataIdent";
    pub const DATA_RECORD: &str = "Param_DataRecor";
    pub const DTC_SETTING_TYPE: &str = "Param_DTCSettiType";
    pub const SUPPRESS_POSITIVE_RESPONSE: &str = "Param_SupprPositRespoMessaIndicBit";
    /// The precondition list in `checkProgrammingPreconditions`'s response.
    pub const PRECONDITION_LIST: &str = "Param_ProgrPrecoList";
}

/// The TEXTTABLE option that switches DTC storing back on / off.
mod dtc_setting {
    pub const ON: &str = "On";
    pub const OFF: &str = "Off";
}

/// OBD-II service `$04`, clear/reset emission-related diagnostic information.
const OBD_CLEAR_EMISSION_DTCS: u8 = 0x04;

/// ISO 14229 puts the suppress-positive-response flag in bit 7 of a
/// sub-function byte.
const SUPPRESS_POSITIVE_RESPONSE_BIT: u8 = 0x80;

/// Whether this service's encoded request asks the ECU not to answer.
fn suppresses_response(service: &DiagService) -> bool {
    RequestBuilder::new(service)
        .build()
        .ok()
        .and_then(|request| request.get(1).copied())
        .is_some_and(|sub_function| sub_function & SUPPRESS_POSITIVE_RESPONSE_BIT != 0)
}

/// The precondition that OBD `$04` fixes, as the database names it.
pub const READINESS_CODE_NOT_RESET: &str = "Readiness_code_not_resetted";

/// One entry of a `checkProgrammingPreconditions` status record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Precondition {
    /// The TEXTTABLE code, when the entry decoded to one.
    pub code: Option<i64>,
    /// For display: translated where ODIS has a translation, so not
    /// comparable to a database name — see
    /// [`ServiceCatalog::precondition_code`].
    pub name: String,
}

impl std::fmt::Display for Precondition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

/// The services one ECU offers, indexed for the programming sequence.
///
/// Each lookup takes the first service of a semantic whose short name contains
/// a distinguishing fragment, which is how the catalog separates e.g.
/// `DiagnServi_RoutiContrEraseMemor` from `DiagnServi_RoutiContrCheckMemor`.
pub struct ServiceCatalog<'a> {
    pub file: &'a ServicesFile,
}

impl<'a> ServiceCatalog<'a> {
    pub fn new(file: &'a ServicesFile) -> Self {
        Self { file }
    }

    fn find(&self, semantic: &'static str, contains: &'static str) -> Result<&'a DiagService> {
        self.file
            .services
            .iter()
            .filter(|s| s.semantic == semantic)
            .find(|s| s.short_name.contains(contains))
            .ok_or_else(|| FlashError::ServiceNotFound {
                bv: self.file.bv_short_name.clone(),
                semantic,
                wanted: contains,
            })
    }

    pub fn programming_session(&self) -> Result<&'a DiagService> {
        self.find("SESSION", "ECUProgrSessi")
    }

    pub fn extended_session(&self) -> Result<&'a DiagService> {
        self.find("SESSION", "ExtenSessi")
    }

    /// `TesterPresent`, preferring the flavour that answers — the catalog
    /// carries a suppressed one too.
    pub fn tester_present(&self) -> Result<&'a DiagService> {
        let answering = self
            .file
            .services
            .iter()
            .filter(|s| s.semantic == "TESTERPRESENT" && s.short_name.contains("TestePrese"))
            .find(|s| !suppresses_response(s));
        match answering {
            Some(service) => Ok(service),
            None => self.find("TESTERPRESENT", "TestePrese"),
        }
    }

    pub fn request_seed(&self) -> Result<&'a DiagService> {
        self.find("SECURITY", "RequeSeed")
    }

    pub fn send_key(&self) -> Result<&'a DiagService> {
        self.find("SECURITY", "SendKey")
    }

    pub fn check_programming_preconditions(&self) -> Result<&'a DiagService> {
        self.find("ROUTINE", "CheckProgrPreco")
    }

    /// `ControlDTCSetting` — one service, the on/off state a parameter.
    pub fn control_dtc_setting(&self) -> Result<&'a DiagService> {
        self.find_named("ContrDTCSetti")
    }

    /// The generic `WriteDataByIdentifier` — a DID and a data record, both
    /// caller-supplied. It is what ODIS's `MCD3_WriteFinge` reaches for first.
    pub fn write_data_by_identifier(&self) -> Result<&'a DiagService> {
        self.find("STOREDDATAWRITE", "WriteDataByIdentGenerServi")
    }

    /// `ECUReset` hardReset — the flash's closing step.
    pub fn ecu_reset(&self) -> Result<&'a DiagService> {
        self.find_named("ECUResetHardReset")
    }

    /// `CommunicationControl`. The state is not a parameter here: the data
    /// declares one service per control type, each fully constant.
    pub fn communication_control(&self, enable_tx: bool) -> Result<&'a DiagService> {
        self.find_named(if enable_tx {
            "CommuContrEnablRxAndTx"
        } else {
            "CommuContrEnablRxAndDisabTx"
        })
    }

    /// The OBD-II emissions clear, if this module carries one — emissions ECUs
    /// do, a body module does not. ODIS hardcodes the byte instead; from the
    /// catalog, a module without one is simply never sent it.
    pub fn emission_dtc_clear(&self) -> Option<&'a DiagService> {
        self.file
            .services
            .iter()
            .filter(|s| s.semantic == "FAULTCLEAR")
            .find(|s| s.request_bytes.as_deref() == Some(&[OBD_CLEAR_EMISSION_DTCS]))
    }

    pub fn check_programming_dependencies(&self) -> Result<&'a DiagService> {
        self.find("ROUTINE", "CheckProgrDepen")
    }

    /// The preconditions named in a `checkProgrammingPreconditions` response.
    ///
    /// `Param_ProgrPrecoList` is an END-OF-PDU-FIELD of one-byte TEXTTABLE
    /// entries; empty means every precondition is met. `Err` carries the raw
    /// bytes when the data has no response structure to decode against.
    pub fn preconditions(&self, response: &[u8]) -> std::result::Result<Vec<Precondition>, String> {
        let structure = self
            .precondition_list_dop()
            .ok_or_else(|| hex_bytes(response))?;
        // The list parameter is a marker row at its own path; the entries are
        // the rows nested below it.
        let list = structure
            .parameters
            .iter()
            .find(|p| p.short_name.as_deref() == Some(param::PRECONDITION_LIST))
            .and_then(|p| p.display_name())
            .ok_or_else(|| hex_bytes(response))?;
        Ok(mcd_db::codec::decode_structure_into(structure, response)
            .iter()
            .filter(|row| row.path.starts_with(list) && row.path.len() > list.len())
            .map(|row| match &row.value {
                mcd_db::codec::DecodedValue::Enum { code, label } => Precondition {
                    code: Some(*code),
                    name: label.clone(),
                },
                other => Precondition {
                    code: None,
                    name: other.display(),
                },
            })
            .collect())
    }

    /// The coded value the precondition table gives the **engineering** name
    /// `name`. Decoded names come back translated and cannot be compared to a
    /// database name; the code can.
    pub fn precondition_code(&self, name: &str) -> Option<i64> {
        let list = self
            .precondition_list_dop()?
            .parameters
            .iter()
            .find(|p| p.short_name.as_deref() == Some(param::PRECONDITION_LIST))?
            .dop
            .as_ref()?;
        let Dop::EndOfPdu { structure, .. } = list else {
            return None;
        };
        let Dop::Leaf(leaf) = structure.parameters.first()?.dop.as_ref()? else {
            return None;
        };
        leaf.compu_scales
            .iter()
            .find(|s| s.long_name.as_deref() == Some(name))?
            .lower_limit
            .as_i64()
    }

    /// The `checkProgrammingPreconditions` positive-response structure.
    fn precondition_list_dop(&self) -> Option<&'a Structure> {
        self.check_programming_preconditions()
            .ok()?
            .pos_response
            .as_ref()
    }

    pub fn erase_memory(&self) -> Result<&'a DiagService> {
        self.find("ROUTINE", "EraseMemor")
    }

    pub fn check_memory(&self) -> Result<&'a DiagService> {
        self.find("ROUTINE", "CheckMemor")
    }

    pub fn request_download(&self) -> Result<&'a DiagService> {
        self.find("DOWNLOAD", "RequeDownl")
    }

    /// `TransferData` and `RequestTransferExit` carry no semantic; they reach
    /// the catalog through their functional class, so they are found by name.
    pub fn transfer_data(&self) -> Result<&'a DiagService> {
        self.find_named("TransData")
    }

    pub fn request_transfer_exit(&self) -> Result<&'a DiagService> {
        self.find_named("RequeTransExit")
    }

    fn find_named(&self, contains: &'static str) -> Result<&'a DiagService> {
        self.file
            .services
            .iter()
            .find(|s| s.short_name.contains(contains))
            .ok_or_else(|| FlashError::ServiceNotFound {
                bv: self.file.bv_short_name.clone(),
                semantic: "(any)",
                wanted: contains,
            })
    }
}

/// Whether `services` describes an ECU that can be programmed at all — the
/// four services every plan needs, whatever its blocks look like.
///
/// A GUI uses it to decide whether to offer a flash screen for the connected
/// module, before any container has been picked. It is deliberately coarse:
/// [`missing_programming_services`] is the per-plan check.
pub fn supports_programming(services: &ServicesFile) -> bool {
    let catalog = ServiceCatalog::new(services);
    catalog.programming_session().is_ok()
        && catalog.request_download().is_ok()
        && catalog.transfer_data().is_ok()
        && catalog.request_transfer_exit().is_ok()
}

/// The services [`crate::flash`] will need for `plan` under `options` that
/// this ECU's catalog cannot supply, described one per entry.
///
/// Empty means the sequence can be encoded end to end. A caller checks this
/// up front so a missing service refuses the flash before the first request
/// rather than part-way through the block transfers.
pub fn missing_programming_services(
    plan: &FlashPlan,
    services: &ServicesFile,
    options: &ExecOptions,
) -> Vec<String> {
    let catalog = ServiceCatalog::new(services);
    let mut missing = Vec::new();
    let mut need = |result: Result<&DiagService>| {
        if let Err(e) = result {
            missing.push(e.to_string());
        }
    };

    need(catalog.programming_session());
    if plan.sa2.is_some() {
        need(catalog.request_seed());
        need(catalog.send_key());
    }
    if options.check_preconditions {
        need(catalog.check_programming_preconditions());
    }
    if options.check_dependencies {
        need(catalog.check_programming_dependencies());
    }
    if plan.steps.iter().any(|s| s.kind.erases()) {
        need(catalog.erase_memory());
    }
    if plan.steps.iter().any(|s| s.kind.downloads()) {
        need(catalog.request_download());
        need(catalog.transfer_data());
        need(catalog.request_transfer_exit());
    }
    if plan.steps.iter().any(|s| !s.check_record.is_empty()) {
        need(catalog.check_memory());
    }
    // Blocking, not optional: VW ECUs refuse eraseMemory until the fingerprint
    // is written.
    if !options.fingerprint.is_empty() {
        need(catalog.write_data_by_identifier());
    }
    missing
}

/// The best-effort steps this ECU's catalog cannot supply, one per entry.
///
/// Unlike [`missing_programming_services`] these never block a flash — the bus
/// quieting, the emissions clear and the reset are not the programming
/// sequence itself. A caller shows them as warnings.
pub fn unavailable_optional_services(
    services: &ServicesFile,
    options: &ExecOptions,
) -> Vec<String> {
    let catalog = ServiceCatalog::new(services);
    let mut missing = Vec::new();
    if options.quiet_the_bus {
        for result in [
            catalog.control_dtc_setting(),
            catalog.communication_control(false),
            catalog.communication_control(true),
        ] {
            if let Err(e) = result {
                missing.push(e.to_string());
            }
        }
    }
    if options.clear_emission_dtcs && catalog.emission_dtc_clear().is_none() {
        missing.push(
            "this module declares no OBD-II emissions clear, so a readiness-code \
             precondition cannot be recovered from"
                .to_owned(),
        );
    }
    if options.reset_after {
        if let Err(e) = catalog.ecu_reset() {
            missing.push(format!("{e} — the module will not be reset"));
        }
    }
    missing
}

/// Builds the sequence's requests for one plan against one ECU's services.
pub struct Sequence<'a> {
    pub plan: &'a FlashPlan,
    pub catalog: ServiceCatalog<'a>,
}

impl<'a> Sequence<'a> {
    pub fn new(plan: &'a FlashPlan, services: &'a ServicesFile) -> Self {
        Self {
            plan,
            catalog: ServiceCatalog::new(services),
        }
    }

    /// `DiagnosticSessionControl` into the programming session.
    pub fn programming_session(&self) -> Result<Vec<u8>> {
        RequestBuilder::new(self.catalog.programming_session()?).build()
    }

    pub fn extended_session(&self) -> Result<Vec<u8>> {
        RequestBuilder::new(self.catalog.extended_session()?).build()
    }

    /// `TesterPresent` with the suppress-positive-response bit clear: an
    /// unanswered keepalive stalls for a transport timeout and proves nothing
    /// about the session.
    pub fn tester_present(&self) -> Result<Vec<u8>> {
        let mut request = RequestBuilder::new(self.catalog.tester_present()?).build()?;
        if let Some(sub_function) = request.get_mut(1) {
            *sub_function &= !SUPPRESS_POSITIVE_RESPONSE_BIT;
        }
        Ok(request)
    }

    /// The `0x22` request for the ident-reading service named `short_name`,
    /// or `None` when the catalog has no such service or it needs a value the
    /// database does not supply.
    pub fn ident_read_request(&self, short_name: &str) -> Option<Vec<u8>> {
        let service = self
            .catalog
            .file
            .services
            .iter()
            .find(|s| s.short_name == short_name)?;
        service
            .request_bytes
            .clone()
            .or_else(|| RequestBuilder::new(service).build().ok())
    }

    pub fn check_programming_preconditions(&self) -> Result<Vec<u8>> {
        RequestBuilder::new(self.catalog.check_programming_preconditions()?).build()
    }

    /// See [`ServiceCatalog::preconditions`].
    pub fn preconditions(&self, response: &[u8]) -> std::result::Result<Vec<Precondition>, String> {
        self.catalog.preconditions(response)
    }

    /// See [`ServiceCatalog::precondition_code`].
    pub fn precondition_code(&self, name: &str) -> Option<i64> {
        self.catalog.precondition_code(name)
    }

    /// `ControlDTCSetting`, with the suppress-positive-response bit set:
    /// these go out functionally, and every module would otherwise answer.
    pub fn control_dtc_setting(&self, on: bool) -> Result<Vec<u8>> {
        RequestBuilder::new(self.catalog.control_dtc_setting()?)
            .set(
                param::DTC_SETTING_TYPE,
                if on {
                    dtc_setting::ON
                } else {
                    dtc_setting::OFF
                },
            )
            .set(param::SUPPRESS_POSITIVE_RESPONSE, "TRUE")
            .build()
    }

    /// `CommunicationControl`. Its database defaults already carry the
    /// control type, the network selection and the suppress bit.
    pub fn communication_control(&self, enable_tx: bool) -> Result<Vec<u8>> {
        RequestBuilder::new(self.catalog.communication_control(enable_tx)?).build()
    }

    /// `WriteDataByIdentifier` for one fingerprint record.
    pub fn write_data_by_identifier(&self, did: u16, data: Vec<u8>) -> Result<Vec<u8>> {
        RequestBuilder::new(self.catalog.write_data_by_identifier()?)
            .set(param::RECORD_DATA_IDENTIFIER, did as u64)
            .set(param::DATA_RECORD, data)
            .build()
    }

    /// `ECUReset` hardReset.
    pub fn ecu_reset(&self) -> Result<Vec<u8>> {
        RequestBuilder::new(self.catalog.ecu_reset()?).build()
    }

    /// The OBD-II emissions clear if this module has one, with whether the
    /// data addresses it functionally.
    pub fn emission_dtc_clear(&self) -> Option<(Vec<u8>, bool)> {
        let service = self.catalog.emission_dtc_clear()?;
        Some((
            service.request_bytes.clone()?,
            service.addressing == Addressing::Functional,
        ))
    }

    pub fn check_programming_dependencies(&self) -> Result<Vec<u8>> {
        RequestBuilder::new(self.catalog.check_programming_dependencies()?).build()
    }

    /// `SecurityAccess` requestSeed at `level`.
    pub fn request_seed(&self, level: u8) -> Result<Vec<u8>> {
        RequestBuilder::new(self.catalog.request_seed()?)
            .set(param::SECURITY_LEVEL, level)
            .build()
    }

    /// `SecurityAccess` sendKey. `level` is the requestSeed level plus one.
    pub fn send_key(&self, level: u8, key: Vec<u8>) -> Result<Vec<u8>> {
        RequestBuilder::new(self.catalog.send_key()?)
            .set(param::SECURITY_LEVEL, level)
            .set(param::SECURITY_KEY, key)
            .build()
    }

    /// `RoutineControl` eraseMemory for one step.
    pub fn erase(&self, step: &FlashStep) -> Result<Vec<u8>> {
        let f = self.plan.alfids.erase;
        RequestBuilder::new(self.catalog.erase_memory()?)
            .set(param::ADDRESS_FORMAT, f.address_bytes)
            .set(param::LENGTH_FORMAT, f.length_bytes)
            .set(param::ADDRESS, f.encode_address(step.address))
            .set(param::SIZE, f.encode_length(step.announced_size))
            .build()
    }

    /// `RequestDownload` for one step. The announced size is the decompressed
    /// length, not the payload length.
    pub fn request_download(&self, step: &FlashStep) -> Result<Vec<u8>> {
        let f = self.plan.alfids.download;
        RequestBuilder::new(self.catalog.request_download()?)
            .set(param::COMPRESSION, step.compression_type())
            .set(param::ENCRYPTION, step.encryption_type())
            .set(param::ADDRESS_FORMAT, f.address_bytes)
            .set(param::LENGTH_FORMAT, f.length_bytes)
            .set(param::ADDRESS, f.encode_address(step.address))
            .set(param::SIZE, f.encode_length(step.announced_size))
            .build()
    }

    /// `TransferData` for one chunk. `counter` wraps at 8 bits, starting at 1
    /// for the first chunk of each download.
    pub fn transfer_data(&self, counter: u8, chunk: &[u8]) -> Result<Vec<u8>> {
        RequestBuilder::new(self.catalog.transfer_data()?)
            .set(param::BLOCK_SEQUENCE_COUNTER, counter)
            .set(param::TRANSFER_RECORD, chunk.to_vec())
            .build()
    }

    pub fn request_transfer_exit(&self) -> Result<Vec<u8>> {
        RequestBuilder::new(self.catalog.request_transfer_exit()?).build()
    }

    /// `RoutineControl` checkMemory for one step, or `None` when the session
    /// declares neither a checksum nor a signature for it.
    ///
    /// The record's length key is filled from the record itself. Address and
    /// size are supplied too, but the service's parameter list decides whether
    /// they appear: at VW80126 2.0.0 the check formats are zero, so both
    /// encode to nothing, and a 2.0 service omits the parameters outright.
    pub fn check_memory(&self, step: &FlashStep) -> Result<Option<Vec<u8>>> {
        if step.check_record.is_empty() {
            return Ok(None);
        }
        let f = self.plan.alfids.check;
        RequestBuilder::new(self.catalog.check_memory()?)
            .set(param::ADDRESS_FORMAT, f.address_bytes)
            .set(param::LENGTH_FORMAT, f.length_bytes)
            .set(param::ADDRESS, f.encode_address(step.address))
            .set(param::SIZE, f.encode_length(step.announced_size))
            .set(param::CHECK, step.check_record.clone())
            .build()
            .map(Some)
    }
}

pub(crate) fn hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `hex_bytes`, truncated: a `TransferData` request carries kilobytes.
pub(crate) fn hex_preview(bytes: &[u8]) -> String {
    const HEAD: usize = 12;
    match bytes.len() {
        n if n <= HEAD => hex_bytes(bytes),
        n => format!("{} … {n} bytes", hex_bytes(&bytes[..HEAD])),
    }
}
