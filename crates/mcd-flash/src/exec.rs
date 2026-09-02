//! Driving a flash plan over a UDS channel.
//!
//! The sequence is VW80126's and is the same for every module; everything that
//! varies — request layouts, format widths, block addresses, sizes, data
//! format, check records, the seed/key script — comes from the container and
//! the ECU's services.

use mcd_schema::ServicesFile;
use mqb_sa2::Sa2Vm;

use crate::error::FlashError;
use crate::plan::{FlashPlan, FlashStep};
use crate::sequence::{hex_preview, Precondition, Sequence};

type Result<T> = std::result::Result<T, FlashError>;

/// A request/response channel to one ECU.
///
/// The implementation owns transport, timeouts and response-pending handling.
/// It returns the **complete positive response, including the response service
/// id**, or an error for a negative one. All requests must run in one
/// diagnostic session: security access and the programming session do not
/// survive a re-entry.
pub trait UdsChannel {
    fn request(&mut self, request: &[u8]) -> impl std::future::Future<Output = Result<Vec<u8>>>;

    /// Send bus-wide, without waiting: the quieting requests carry the
    /// suppress-positive-response bit, so there is no answer to wait for.
    ///
    /// The default says this channel has no functional address — a hardware
    /// ISO 15765 channel fixes its id pair at open, DoIP routes by logical
    /// address. Callers treat that as a skip.
    fn send_functional(&mut self, request: &[u8]) -> impl std::future::Future<Output = Result<()>> {
        let _ = request;
        async { Err(FlashError::NoFunctionalChannel) }
    }

    /// As [`UdsChannel::send_functional`], but consuming one answer.
    ///
    /// Mode `$04` has no suppress bit and answers with response-pending
    /// frames. Left in flight, that answer surfaces on the physical channel —
    /// they share the ECU's response id — mid-request.
    fn request_functional(
        &mut self,
        request: &[u8],
    ) -> impl std::future::Future<Output = Result<Vec<u8>>> {
        let _ = request;
        async { Err(FlashError::NoFunctionalChannel) }
    }
}

/// What the flash is doing, for a caller's progress display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    CheckingIdents,
    CheckingPreconditions,
    /// OBD-II mode `$04`, then a re-check.
    ClearingEmissionDtcs,
    /// `ControlDTCSetting Off` + `CommunicationControl`, bus-wide.
    QuietingTheBus,
    EnteringProgrammingSession,
    Authenticating,
    /// The fingerprint DID writes — who programmed this ECU, and when.
    WritingFingerprint,
    /// Starting a step; `index` is zero-based over [`FlashPlan::steps`].
    Step {
        index: usize,
        total: usize,
        block: String,
    },
    Erasing {
        block: String,
    },
    Transferring {
        block: String,
        sent: usize,
        total: usize,
    },
    Checking {
        block: String,
    },
    VerifyingDependencies,
    /// The undo of [`Progress::QuietingTheBus`]; runs even on failure.
    RestoringTheBus,
    /// `ECUReset` hardReset — the ECU reboots into the new firmware.
    Resetting,
    Complete,
}

/// One fingerprint alternative: the DID writes it is made of, all of which
/// the ECU must accept. See [`ExecOptions::fingerprint`].
pub type FingerprintAttempt = Vec<(u16, Vec<u8>)>;

/// How to run a plan.
#[derive(Debug, Clone)]
pub struct ExecOptions {
    /// `SecurityAccess` requestSeed level. sendKey uses `level + 1`.
    pub security_level: u8,
    /// Largest `TransferData` payload, excluding the service id and block
    /// sequence counter. Clamp to the ECU's `maxNumberOfBlockLength` minus
    /// two, which [`RequestDownload`]'s response reports.
    pub max_transfer_size: usize,
    /// Run `checkProgrammingPreconditions` before programming.
    pub check_preconditions: bool,
    /// Run `checkProgrammingDependencies` after the last block.
    pub check_dependencies: bool,
    /// Read the session's `EXPECTED-IDENT`s off the ECU and refuse to program
    /// unless they match. Turning this off flashes a container the ECU does
    /// not declare itself compatible with.
    pub check_idents: bool,
    /// `ControlDTCSetting Off` and `CommunicationControl` enableRx/disableTx
    /// before programming, undone afterwards. Functional, so a channel
    /// without a functional address skips both.
    pub quiet_the_bus: bool,
    /// Where the readiness code is the ECU's only unfulfilled precondition,
    /// send mode `$04` and re-check, as ODIS does. Functional where the data
    /// says so, falling back to the physical channel on an interface that
    /// carries no bus-wide request id. Off, the precondition failure stands.
    pub clear_emission_dtcs: bool,
    /// `ECUReset` hardReset after the dependency check, so the ECU reboots
    /// into what was just written instead of sitting in the programming
    /// session until its S3 timeout.
    pub reset_after: bool,
    /// Fingerprint alternatives, tried in order after SecurityAccess. The
    /// first attempt the ECU accepts in full ends the step; exhausting the
    /// list is an error. On VW that is `0xF15A` (BCD date and workshop code),
    /// with the `0xF199` / `0xF198` pair as the fallback. The DIDs are the
    /// caller's; empty writes none.
    pub fingerprint: Vec<FingerprintAttempt>,
}

impl Default for ExecOptions {
    fn default() -> Self {
        Self {
            security_level: 0x11,
            max_transfer_size: 0xFFD,
            check_preconditions: true,
            check_dependencies: true,
            check_idents: true,
            quiet_the_bus: true,
            clear_emission_dtcs: true,
            reset_after: true,
            fingerprint: Vec::new(),
        }
    }
}

/// Sends one request, tagging a failure — and a `debug` trace line — with the
/// step it belongs to.
async fn ask<C: UdsChannel>(channel: &mut C, step: &str, request: &[u8]) -> Result<Vec<u8>> {
    tracing::debug!("{step}");
    channel
        .request(request)
        .await
        .map_err(|e| step_error(step, request, e))
}

/// [`ask`], bus-wide. [`FlashError::NoFunctionalChannel`] passes through
/// unwrapped: the caller handles it.
async fn ask_functional<C: UdsChannel>(
    channel: &mut C,
    step: &str,
    request: &[u8],
) -> Result<Vec<u8>> {
    tracing::debug!("{step} (functional)");
    channel
        .request_functional(request)
        .await
        .map_err(|e| match e {
            FlashError::NoFunctionalChannel => e,
            other => step_error(step, request, other),
        })
}

fn step_error(step: &str, request: &[u8], source: FlashError) -> FlashError {
    FlashError::Step {
        step: step.to_owned(),
        request: hex_preview(request),
        source: Box::new(source),
    }
}

/// `TesterPresent`: either side of the session switch, after authentication,
/// and between blocks. Best effort — the sequence's own requests are what
/// prove the session is alive.
async fn keepalive<C: UdsChannel>(channel: &mut C, seq: &Sequence<'_>) {
    match seq.tester_present() {
        Ok(request) => {
            if let Err(e) = ask(channel, "TesterPresent", &request).await {
                tracing::warn!("{e}");
            }
        }
        Err(e) => tracing::warn!("TesterPresent: {e}"),
    }
}

/// Runs `plan` against an ECU.
///
/// The caller opens the **extended** session and reports progress; this drives
/// everything from the ident check to the dependency check.
///
/// Order is ODIS's: idents and `checkProgrammingPreconditions` run in the
/// extended session, *before* the switch into the programming session. Both
/// answer conditionsNotCorrect once the ECU is already programming.
pub async fn flash<C: UdsChannel>(
    channel: &mut C,
    plan: &FlashPlan,
    services: &ServicesFile,
    options: &ExecOptions,
    mut progress: impl FnMut(Progress),
) -> Result<()> {
    let seq = Sequence::new(plan, services);

    if options.check_idents {
        progress(Progress::CheckingIdents);
        check_idents(channel, plan, &seq).await?;
    }

    if options.check_preconditions {
        progress(Progress::CheckingPreconditions);
        preconditions(channel, &seq, options, &mut progress).await?;
    }

    let quieted = if options.quiet_the_bus {
        progress(Progress::QuietingTheBus);
        quiet_the_bus(channel, &seq).await
    } else {
        false
    };

    let result = program(channel, plan, &seq, options, &mut progress).await;

    // Unconditional: a failure part-way through would otherwise leave every
    // module with DTC storing off and its transmitters disabled.
    if quieted {
        progress(Progress::RestoringTheBus);
        restore_the_bus(channel, &seq).await;
    }
    result?;

    progress(Progress::Complete);
    Ok(())
}

/// The programming session and everything inside it.
async fn program<C: UdsChannel>(
    channel: &mut C,
    plan: &FlashPlan,
    seq: &Sequence<'_>,
    options: &ExecOptions,
    progress: &mut impl FnMut(Progress),
) -> Result<()> {
    keepalive(channel, seq).await;
    progress(Progress::EnteringProgrammingSession);
    ask(channel, "programming session", &seq.programming_session()?).await?;
    keepalive(channel, seq).await;

    if let Some(script) = &plan.sa2 {
        progress(Progress::Authenticating);
        authenticate(channel, seq, script, options.security_level).await?;
        keepalive(channel, seq).await;
    }

    if !options.fingerprint.is_empty() {
        progress(Progress::WritingFingerprint);
        write_fingerprint(channel, seq, &options.fingerprint).await?;
        keepalive(channel, seq).await;
    }

    let total = plan.steps.len();
    for (index, step) in plan.steps.iter().enumerate() {
        progress(Progress::Step {
            index,
            total,
            block: step.block.clone(),
        });
        run_step(channel, seq, step, options, progress).await?;
        keepalive(channel, seq).await;
    }

    if options.check_dependencies {
        progress(Progress::VerifyingDependencies);
        ask(
            channel,
            "checkProgrammingDependencies",
            &seq.check_programming_dependencies()?,
        )
        .await?;
    }

    // Before the bus is restored, as ODIS orders it. Not fatal: the blocks are
    // written and checked by now, and an ECU that answers late or not at all
    // still reboots.
    if options.reset_after {
        progress(Progress::Resetting);
        match seq.ecu_reset() {
            Ok(request) => {
                if let Err(e) = ask(channel, "ECUReset hardReset", &request).await {
                    tracing::warn!("{e}");
                }
            }
            Err(e) => tracing::warn!("ECUReset: {e}"),
        }
    }
    Ok(())
}

/// Reads each `EXPECTED-IDENT` off the ECU and refuses a mismatch.
///
/// The container's `IDENT-DESC` names the service that reads each one; an
/// ident with no reader, or whose reader is not in the catalog, is skipped —
/// it cannot be checked, and failing on that would block a flash the data does
/// not actually contradict.
async fn check_idents<C: UdsChannel>(
    channel: &mut C,
    plan: &FlashPlan,
    seq: &Sequence<'_>,
) -> Result<()> {
    for ident in &plan.expected_idents {
        let Some(reader) = plan.ident_reader(&ident.short_name) else {
            tracing::debug!(ident = ident.short_name, "no IDENT-DESC reader; skipping");
            continue;
        };
        let Some(request) = seq.ident_read_request(reader) else {
            tracing::debug!(
                ident = ident.short_name,
                reader,
                "reader not in the catalog"
            );
            continue;
        };
        let step = format!("read ident {}", ident.short_name);
        let response = ask(channel, &step, &request).await?;
        // 62 <did hi> <did lo> <value…>
        let value = String::from_utf8_lossy(response.get(3..).unwrap_or_default())
            .trim_end()
            .trim_end_matches('\0')
            .to_owned();
        if !plan.accepts_ident(&ident.short_name, &value) {
            return Err(FlashError::IdentMismatch {
                ident: ident.short_name.clone(),
                found: value,
                expected: ident.values.clone(),
            });
        }
        tracing::debug!(ident = ident.short_name, value, "ident matches");
    }
    Ok(())
}

/// Runs `checkProgrammingPreconditions` and refuses to program if the ECU
/// names anything it will not program under.
///
/// The routine answers *positively* with a list of the preconditions it is
/// unhappy about; an empty list is the all-clear. ODIS recovers from exactly
/// one of them — `Readiness_code_not_resetted`, alone — by sending OBD-II mode
/// `$04` functionally and re-checking, which is what the retry here does.
/// Anything else stands, named.
async fn preconditions<C: UdsChannel>(
    channel: &mut C,
    seq: &Sequence<'_>,
    options: &ExecOptions,
    progress: &mut impl FnMut(Progress),
) -> Result<()> {
    let unfulfilled = check_preconditions(channel, seq).await?;
    if unfulfilled.is_empty() {
        return Ok(());
    }
    tracing::warn!(
        preconditions = ?unfulfilled.iter().map(|p| &p.name).collect::<Vec<_>>(),
        "unfulfilled programming preconditions"
    );

    // By coded value: decoded names come back translated, so they will not
    // compare against the database name ODIS tests.
    let readiness = seq.precondition_code(crate::sequence::READINESS_CODE_NOT_RESET);
    let recoverable = options.clear_emission_dtcs
        && unfulfilled.len() == 1
        && readiness.is_some()
        && unfulfilled[0].code == readiness;
    if !recoverable {
        return Err(unfulfilled_error(unfulfilled));
    }

    let Some((clear, functional)) = seq.emission_dtc_clear() else {
        tracing::warn!("this module declares no OBD emissions clear");
        return Err(unfulfilled_error(unfulfilled));
    };
    progress(Progress::ClearingEmissionDtcs);
    // Addressed as the service declares it; on VW that is functional. A channel
    // with no bus-wide id sends it physically instead: the precondition is
    // about this module's readiness code, and mode $04 is answered on a
    // physical address too. Only the rest of the bus keeps its emissions DTCs.
    if functional {
        match ask_functional(channel, EMISSION_CLEAR, &clear).await {
            Ok(_) => {}
            Err(FlashError::NoFunctionalChannel) => {
                tracing::warn!(
                    "no bus-wide request id on this interface — sending the emissions clear \
                     physically, to the module being programmed"
                );
                ask(channel, EMISSION_CLEAR, &clear).await?;
            }
            Err(e) => return Err(e),
        }
    } else {
        ask(channel, EMISSION_CLEAR, &clear).await?;
    }

    progress(Progress::CheckingPreconditions);
    let unfulfilled = check_preconditions(channel, seq).await?;
    if unfulfilled.is_empty() {
        return Ok(());
    }
    Err(unfulfilled_error(unfulfilled))
}

/// Step label for the OBD-II emissions clear.
const EMISSION_CLEAR: &str = "OBD-II emissions clear ($04)";

fn unfulfilled_error(unfulfilled: Vec<Precondition>) -> FlashError {
    FlashError::UnfulfilledPreconditions {
        conditions: unfulfilled.into_iter().map(|p| p.name).collect(),
    }
}

/// One `checkProgrammingPreconditions` round, decoded.
async fn check_preconditions<C: UdsChannel>(
    channel: &mut C,
    seq: &Sequence<'_>,
) -> Result<Vec<Precondition>> {
    let response = ask(
        channel,
        "checkProgrammingPreconditions",
        &seq.check_programming_preconditions()?,
    )
    .await?;
    seq.preconditions(&response).or_else(|record| {
        // No response structure in the data. A clear answer carries only the
        // routine id echo, so any tail is still a refusal — as bytes, not names.
        if response.len() <= 4 {
            Ok(Vec::new())
        } else {
            Err(FlashError::UnfulfilledPreconditions {
                conditions: vec![record],
            })
        }
    })
}

/// `ControlDTCSetting Off` and `CommunicationControl` enableRx/disableTx,
/// functionally addressed. Best effort; returns whether anything went out, so
/// a channel that skipped both has nothing to restore.
async fn quiet_the_bus<C: UdsChannel>(channel: &mut C, seq: &Sequence<'_>) -> bool {
    let mut sent = false;
    for request in [
        seq.control_dtc_setting(false),
        seq.communication_control(false),
    ] {
        match request {
            Ok(request) => match channel.send_functional(&request).await {
                Ok(()) => sent = true,
                Err(e) => tracing::warn!("quieting the bus: {e}"),
            },
            Err(e) => tracing::warn!("quieting the bus: {e}"),
        }
    }
    sent
}

/// The undo, in reverse: communication comes back before fault logging does.
async fn restore_the_bus<C: UdsChannel>(channel: &mut C, seq: &Sequence<'_>) {
    for request in [
        seq.communication_control(true),
        seq.control_dtc_setting(true),
    ] {
        match request {
            Ok(request) => {
                if let Err(e) = channel.send_functional(&request).await {
                    tracing::warn!("restoring the bus: {e}");
                }
            }
            Err(e) => tracing::warn!("restoring the bus: {e}"),
        }
    }
}

/// `SecurityAccess`: request a seed, run it through the container's script,
/// send the key back. A zero seed means the ECU is already unlocked.
async fn authenticate<C: UdsChannel>(
    channel: &mut C,
    seq: &Sequence<'_>,
    script: &[u8],
    level: u8,
) -> Result<()> {
    let step = format!("SecurityAccess requestSeed (level 0x{level:02X})");
    let response = ask(channel, &step, &seq.request_seed(level)?).await?;
    // 67 <level> <seed…>
    let seed_bytes = response.get(2..).unwrap_or_default();
    if seed_bytes.iter().all(|b| *b == 0) {
        tracing::debug!("seed is zero — already unlocked");
        return Ok(());
    }
    let seed = seed_bytes
        .iter()
        .fold(0u32, |acc, b| (acc << 8) | *b as u32);
    let key = Sa2Vm::new(script).execute(seed);
    tracing::debug!("SA2: seed 0x{seed:08X} -> key 0x{key:08X}");
    let step = format!("SecurityAccess sendKey (level 0x{:02X})", level + 1);
    let request = seq.send_key(level + 1, key.to_be_bytes().to_vec())?;
    ask(channel, &step, &request).await?;
    Ok(())
}

/// The fingerprint writes, through the ECU's generic `writeDataByIdentifier`.
///
/// The attempts are alternatives; the first the ECU accepts in full ends the
/// step. Exhausting them is fatal: VW ECUs refuse eraseMemory with
/// requestSequenceError until a fingerprint is written, and nothing has been
/// erased at this point.
async fn write_fingerprint<C: UdsChannel>(
    channel: &mut C,
    seq: &Sequence<'_>,
    attempts: &[FingerprintAttempt],
) -> Result<()> {
    let mut refused = Vec::new();
    for attempt in attempts {
        match write_one_fingerprint(channel, seq, attempt).await {
            Ok(()) => return Ok(()),
            Err(e) => {
                tracing::warn!("{e}");
                refused.push(e.to_string());
            }
        }
    }
    Err(FlashError::FingerprintRefused { attempts: refused })
}

async fn write_one_fingerprint<C: UdsChannel>(
    channel: &mut C,
    seq: &Sequence<'_>,
    writes: &FingerprintAttempt,
) -> Result<()> {
    for (did, data) in writes {
        let request = seq.write_data_by_identifier(*did, data.clone())?;
        let step = format!("fingerprint write (DID 0x{did:04X})");
        ask(channel, &step, &request).await?;
    }
    Ok(())
}

async fn run_step<C: UdsChannel>(
    channel: &mut C,
    seq: &Sequence<'_>,
    step: &FlashStep,
    options: &ExecOptions,
    progress: &mut impl FnMut(Progress),
) -> Result<()> {
    let block = &step.block;
    if step.kind.erases() {
        progress(Progress::Erasing {
            block: step.block.clone(),
        });
        ask(channel, &format!("eraseMemory {block}"), &seq.erase(step)?).await?;
    }
    if !step.kind.downloads() {
        return Ok(());
    }

    let request = seq.request_download(step)?;
    let response = ask(channel, &format!("RequestDownload {block}"), &request).await?;
    let chunk_size = negotiated_chunk_size(&response, options.max_transfer_size);

    let total = step.payload.len();
    let mut sent = 0usize;
    let mut counter = 1u8;
    // One label per block, not per chunk.
    let transfer = format!("TransferData {block}");
    for chunk in step.payload.chunks(chunk_size) {
        ask(channel, &transfer, &seq.transfer_data(counter, chunk)?).await?;
        sent += chunk.len();
        counter = counter.wrapping_add(1);
        progress(Progress::Transferring {
            block: step.block.clone(),
            sent,
            total,
        });
    }

    let step_name = format!("RequestTransferExit {block}");
    ask(channel, &step_name, &seq.request_transfer_exit()?).await?;

    if let Some(request) = seq.check_memory(step)? {
        progress(Progress::Checking {
            block: step.block.clone(),
        });
        ask(channel, &format!("checkMemory {block}"), &request).await?;
    }
    Ok(())
}

/// The usable payload per `TransferData`.
///
/// `RequestDownload` answers `74 <lengthFormat> <maxNumberOfBlockLength…>`,
/// where the high nibble of byte 1 is the width of the length that follows.
/// That maximum counts the service id and the block sequence counter, so two
/// bytes come off it.
fn negotiated_chunk_size(response: &[u8], ceiling: usize) -> usize {
    let width = response.get(1).map(|b| (b >> 4) as usize).unwrap_or(0);
    let max = response
        .get(2..2 + width)
        .filter(|s| s.len() == width && width > 0)
        .map(|s| s.iter().fold(0usize, |acc, b| (acc << 8) | *b as usize));
    match max {
        Some(max) if max > 2 => ceiling.min(max - 2),
        _ => ceiling,
    }
    .max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_size_comes_off_the_negotiated_maximum() {
        // 74 20 0FFD → max 0x0FFD, minus the SID and counter.
        assert_eq!(
            negotiated_chunk_size(&[0x74, 0x20, 0x0F, 0xFD], 0xFFFF),
            0xFFB
        );
        // The caller's ceiling still wins when it is lower.
        assert_eq!(
            negotiated_chunk_size(&[0x74, 0x20, 0x0F, 0xFD], 0x100),
            0x100
        );
        // A malformed, absent, or nonsensical maximum — one that leaves no
        // room for the service id and counter — falls back to the ceiling.
        assert_eq!(negotiated_chunk_size(&[0x74], 0x40), 0x40);
        assert_eq!(negotiated_chunk_size(&[0x74, 0x20], 0x40), 0x40);
        assert_eq!(negotiated_chunk_size(&[0x74, 0x10, 0x01], 0x40), 0x40);
        // Never zero.
        assert_eq!(negotiated_chunk_size(&[0x74, 0x10, 0x06], 0), 1);
    }
}
