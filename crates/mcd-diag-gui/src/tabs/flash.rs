//! Flash tab — pick an FRF or ODX-F container, validate it against the
//! connected module, and run the VW80126 programming sequence.
//!
//! Nothing here is per-module knowledge. The container supplies the block
//! addresses, sizes, payloads, checksums and the SA2 script; the connected
//! ECU's own service catalog supplies every request layout (see
//! `docs/odx-flash.md`). This module only decides whether the two agree, and
//! streams progress while `mcd_flash::flash` drives the sequence.

use std::path::{Path, PathBuf};

use iced::widget::{
    button, checkbox, column, container, progress_bar, row, rule, scrollable, text, text_input,
    Column,
};
use iced::{Alignment, Element, Length, Padding, Task};
use tokio::sync::mpsc;
use tokio_stream::wrappers::UnboundedReceiverStream;

use mcd_flash::{
    alfids_for_variant, missing_programming_services, unavailable_optional_services,
    FlashContainer, FlashPlan, FlashStep, Progress, StepKind,
};

use crate::fingerprint::{flash_fingerprint, flash_fingerprint_summary};
use crate::message::Message;
use crate::state::{FlashCandidate, FlashGate, FlashRunState, InterfaceKind, State, Status};
use crate::util::hex_bytes;

// ─── Loading ────────────────────────────────────────────────────────────────

/// Parse every ODX-F flash container in the picked file into a plan.
///
/// An `.frf` is decrypted and its inner ZIP walked; anything else is read as
/// a bare ODX document. A container that parses but is not a flash category,
/// or whose plan cannot be built, is reported rather than silently dropped —
/// an FRF that carries SGO instead of ODX is the common case, and saying so
/// beats an empty list.
///
/// Blocking: FRF decryption and megabyte-scale hex parsing. Call it from
/// `spawn_blocking`.
pub fn load_containers(path: &Path) -> Result<Vec<FlashCandidate>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let is_frf = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("frf"));

    let documents: Vec<(String, Vec<u8>)> = if is_frf {
        let files = mqb_frf::extract_frf(&bytes).map_err(|e| format!("FRF decrypt: {e}"))?;
        let mut odx: Vec<(String, Vec<u8>)> = files
            .into_iter()
            .filter(|(name, _)| name.to_ascii_lowercase().ends_with(".odx"))
            .collect();
        if odx.is_empty() {
            return Err("this FRF carries no ODX — SGO flash data is not supported".into());
        }
        // A ZIP directory has no order worth preserving; sort so the same FRF
        // always lists its containers the same way.
        odx.sort_by(|a, b| a.0.cmp(&b.0));
        odx
    } else {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        vec![(name, bytes)]
    };

    let mut candidates = Vec::new();
    let mut rejected = Vec::new();
    for (source, raw) in documents {
        let xml = String::from_utf8_lossy(&raw);
        match FlashContainer::parse(&xml).and_then(|c| build_plan(&c)) {
            Ok(plan) => candidates.push(FlashCandidate { source, plan }),
            Err(e) => rejected.push(format!("{source}: {e}")),
        }
    }

    if candidates.is_empty() {
        return Err(if rejected.is_empty() {
            "no flash container found in this file".to_string()
        } else {
            rejected.join("; ")
        });
    }
    Ok(candidates)
}

/// Reduce a container to its plan, supplying the ECU-variant ALFID fallback
/// from the container's own `LAYER-REFS`.
///
/// That is where ODIS takes it from too (`setALFIDbyShortName`), and it is
/// only consulted below ECU-MEM spec 3.0.0 — above it a container carrying
/// no `ALFID` is an error, whatever the name table says.
fn build_plan(container: &FlashContainer) -> Result<FlashPlan, mcd_flash::FlashError> {
    let fallback = container.sole_session().and_then(|(mem, session)| {
        container
            .layer_refs_for(mem)
            .iter()
            .find_map(|layer| alfids_for_variant(layer, session.vw80126_version))
    });
    FlashPlan::build(container, fallback)
}

// ─── Validation ─────────────────────────────────────────────────────────────

/// What checking a plan against the connected module turned up.
#[derive(Debug, Default)]
pub struct Validation {
    /// Refuse the flash. Every one of these would either brick the module or
    /// fail part-way through the sequence.
    pub errors: Vec<String>,
    /// Worth reading before pressing the button, but not disqualifying.
    pub warnings: Vec<String>,
}

impl Validation {
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }
}

/// Check `candidate` against the connected ECU and the current options.
pub fn validate(state: &State, candidate: &FlashCandidate) -> Validation {
    let mut v = Validation::default();
    let plan = &candidate.plan;

    if state.session_handle.is_none() {
        v.errors.push("not connected to an ECU".into());
    }

    // The container names the module it was built for. Flashing it into a
    // different one is the mistake worth refusing outright.
    match (plan.base_variant(), state.selected_bv.as_deref()) {
        (Some(target), Some(connected)) if target != connected => v.errors.push(format!(
            "this container targets {target}, but the open module is {connected}"
        )),
        (None, _) => v.warnings.push(
            "the container's LAYER-REFS name no base variant, so the target module \
             cannot be confirmed from the data"
                .into(),
        ),
        _ => {}
    }

    // The ECU variant is advisory: several variants share one container, and
    // the EXPECTED-IDENT check below is the authoritative gate.
    if let (Some(container_ev), Some(detected)) = (
        plan.layer_refs.iter().find(|l| l.starts_with("EV_")),
        state.session.detected_ev.as_deref(),
    ) {
        if container_ev != detected {
            v.warnings.push(format!(
                "the container was built for {container_ev}; this ECU identifies as {detected}"
            ));
        }
    }

    let mut options = state.flash_options.to_exec();
    // `start_flash` fills these in for real; only their presence matters here,
    // so the missing-service check knows the step is wanted.
    options.fingerprint = flash_fingerprint(&state.workshop_code).unwrap_or_default();
    if state.workshop_code.trim().is_empty() {
        v.warnings
            .push("no workshop code — only the programming date is written".into());
    }
    if state.flash_options.parsed_security_level().is_none() {
        v.errors.push(format!(
            "SecurityAccess level {:?} is not a hex byte",
            state.flash_options.security_level
        ));
    }

    match state.session.services.as_deref() {
        None => v
            .errors
            .push("no service catalog for this base variant — re-run `just package-data`".into()),
        Some(services) => {
            for missing in missing_programming_services(plan, services, &options) {
                v.errors.push(missing);
            }
        }
    }

    if plan.steps.is_empty() {
        v.errors
            .push("the container's session lists no data blocks".into());
    }

    if plan.sa2.is_none() {
        v.warnings.push(
            "the container declares no SA2 script, so no SecurityAccess is performed — \
             the ECU will refuse programming if it expects one"
                .into(),
        );
    }

    if !state.flash_options.check_idents && !plan.expected_idents.is_empty() {
        v.warnings.push(
            "ident checking is off — the container's EXPECTED-IDENTs will not be read \
             back off the ECU before programming"
                .into(),
        );
    }

    if state.interface_kind == InterfaceKind::Fake {
        v.warnings
            .push("the Fake fixture adapter answers synthetically; nothing is programmed".into());
    }

    if let Some(services) = state.session.services.as_deref() {
        for missing in unavailable_optional_services(services, &options) {
            v.warnings.push(missing);
        }
    }
    if (options.quiet_the_bus || options.clear_emission_dtcs) && !has_functional_channel(state) {
        v.warnings.push(
            "this interface carries no bus-wide request id: the ControlDTCSetting / \
             CommunicationControl steps will be skipped, and an OBD $04 emissions \
             clear goes to this module alone rather than to the whole bus"
                .into(),
        );
    }

    v
}

/// Whether a flash here can address the bus — see `transport::run_loop`'s
/// `functional` argument. It needs a second ISO-TP context on a raw CAN
/// adapter and a `CP_CanFuncReqId`; TP2.0 is point-to-point and has neither.
fn has_functional_channel(state: &State) -> bool {
    let addr = crate::connect::resolve_addresses(state);
    crate::connect::build_interface(state).is_ok_and(|i| mqb_transport::supports_raw_can(&i))
        && addr.protocol == mcd_db::routing::Protocol::Uds
        && addr.func_tx.is_some()
}

/// Whether one of the identification fields read at connect already carries a
/// value this ident accepts. Advisory only — the executor re-reads each ident
/// off the ECU through the service the container's `IDENT-DESC` names.
fn ident_seen_in_identification(state: &State, values: &[String]) -> bool {
    state
        .session
        .identification
        .values()
        .any(|read| values.iter().any(|want| want.trim_end() == read.trim_end()))
}

// ─── View ───────────────────────────────────────────────────────────────────

pub fn view(state: &State) -> Element<'_, Message> {
    let mut col = Column::new().spacing(8);

    col = col.push(file_row(state));
    if state.flash_loading {
        col = col.push(text("Decrypting and parsing…").size(13));
    }
    if let Some(e) = state.flash_load_error.as_deref() {
        col = col.push(danger(text(e.to_string()).size(13)));
    }
    if state.flash_candidates.len() > 1 {
        col = col.push(candidate_list(state));
    }
    if let Some(candidate) = state.selected_flash_candidate() {
        col = col.push(rule::horizontal(1));
        col = col.push(plan_summary(candidate));
        col = col.push(steps_table(&candidate.plan));
        if !candidate.plan.expected_idents.is_empty() {
            col = col.push(idents_section(state, &candidate.plan));
        }
        col = col.push(rule::horizontal(1));
        col = col.push(options_section(state));
        col = col.push(rule::horizontal(1));
        col = col.push(validation_section(state, candidate));
        col = col.push(action_row(state, candidate));
    } else if !state.flash_candidates.is_empty() {
        col = col.push(text("(pick a container above)").size(13));
    }
    col = col.push(run_section(state));

    scrollable(col)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn file_row(state: &State) -> Element<'_, Message> {
    let busy = state.flash_loading || state.flash_run.is_running();
    row![
        text("Flashware:").width(Length::Fixed(110.0)),
        text_input("path to a .frf or .odx", &state.flash_file).width(Length::Fixed(460.0)),
        button(text("Pick FRF / ODX…").size(13))
            .on_press_maybe((!busy).then_some(Message::BrowseFlashFile)),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

/// One row per container, shown only when a file carries several.
fn candidate_list(state: &State) -> Element<'_, Message> {
    let mut col = Column::new().spacing(2);
    col = col.push(text("Containers in this file:").size(13));
    for (idx, c) in state.flash_candidates.iter().enumerate() {
        let label = format!(
            "{}  —  {} / {}  ({} block(s), {})",
            c.source,
            c.plan.container,
            c.plan.session,
            c.plan.steps.len(),
            human_bytes(c.plan.total_payload_bytes()),
        );
        let btn = button(text(label).size(13).wrapping(text::Wrapping::WordOrGlyph))
            .width(Length::Fill)
            .on_press(Message::FlashCandidateChosen(idx));
        col = if state.selected_flash == Some(idx) {
            col.push(container(btn).style(container::rounded_box))
        } else {
            col.push(btn)
        };
    }
    col.into()
}

fn plan_summary(candidate: &FlashCandidate) -> Element<'_, Message> {
    let plan = &candidate.plan;
    let alfids = &plan.alfids;
    let target = if plan.layer_refs.is_empty() {
        "(none declared)".to_string()
    } else {
        plan.layer_refs.join(", ")
    };
    let rows = [
        ("Source".to_string(), candidate.source.clone()),
        ("Container".to_string(), plan.container.clone()),
        ("Session".to_string(), plan.session.clone()),
        ("Target".to_string(), target),
        ("VW80126".to_string(), plan.vw80126_version.to_string()),
        (
            "ALFIDs".to_string(),
            format!(
                "erase {:02X}, download {:02X}, check {:02X}",
                alfids.erase.to_byte(),
                alfids.download.to_byte(),
                alfids.check.to_byte(),
            ),
        ),
        (
            "SA2 script".to_string(),
            match plan.sa2.as_deref() {
                Some(s) => format!("{} bytes", s.len()),
                None => "(none)".into(),
            },
        ),
        (
            "Payload".to_string(),
            format!(
                "{} across {} block(s)",
                human_bytes(plan.total_payload_bytes()),
                plan.steps.len()
            ),
        ),
    ];
    let mut col = Column::new().spacing(2);
    for (label, value) in rows {
        col = col.push(
            row![
                text(format!("{label}:"))
                    .width(Length::Fixed(110.0))
                    .size(12),
                text(value).size(12).wrapping(text::Wrapping::WordOrGlyph),
            ]
            .spacing(6),
        );
    }
    col.into()
}

fn steps_table(plan: &FlashPlan) -> Element<'_, Message> {
    use iced::widget::table::{self, table};

    table(
        [
            table::column(text("Block").size(12), |s: &FlashStep| {
                text(s.block.clone())
                    .size(12)
                    .wrapping(text::Wrapping::WordOrGlyph)
            })
            .width(Length::Fixed(220.0)),
            table::column(text("Operation").size(12), |s: &FlashStep| {
                text(kind_label(s.kind)).size(12)
            })
            .width(Length::Fixed(130.0)),
            table::column(text("Address").size(12), |s: &FlashStep| {
                text(format!("0x{:X}", s.address)).size(12)
            })
            .width(Length::Fixed(90.0)),
            table::column(text("Announced").size(12), |s: &FlashStep| {
                text(s.announced_size.to_string()).size(12)
            })
            .width(Length::Fixed(100.0)),
            table::column(text("On the wire").size(12), |s: &FlashStep| {
                text(human_bytes(s.payload.len())).size(12)
            })
            .width(Length::Fixed(100.0)),
            table::column(text("Format").size(12), |s: &FlashStep| {
                text(format!("{:02X}", s.data_format_identifier)).size(12)
            })
            .width(Length::Fixed(70.0)),
            table::column(text("checkMemory").size(12), |s: &FlashStep| {
                let record = if s.check_record.is_empty() {
                    "(none)".to_string()
                } else {
                    hex_bytes(&s.check_record)
                };
                text(record).size(12).wrapping(text::Wrapping::WordOrGlyph)
            })
            .width(Length::Fill),
        ],
        plan.steps.iter(),
    )
    .padding_x(6)
    .padding_y(2)
    .into()
}

/// The `EXPECTED-IDENT`s the ECU must report, and how each will be checked.
fn idents_section<'a>(state: &'a State, plan: &'a FlashPlan) -> Element<'a, Message> {
    let mut col = Column::new().spacing(2);
    col = col.push(text("Expected idents").size(14));
    for ident in &plan.expected_idents {
        let checked = match plan.ident_reader(&ident.short_name) {
            Some(reader) => format!("read with {reader}"),
            None => "no IDENT-DESC reader — not checked".to_string(),
        };
        let seen = if ident_seen_in_identification(state, &ident.values) {
            "matches a value read at connect"
        } else {
            "not among the values read at connect"
        };
        col = col.push(
            text(format!(
                "{} = {}  ({checked}; {seen})",
                ident.short_name,
                ident.values.join(" | "),
            ))
            .size(12)
            .wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    col.into()
}

fn options_section(state: &State) -> Element<'_, Message> {
    let o = &state.flash_options;
    let gate = |label: &'static str, which: FlashGate, value: bool| {
        checkbox(value)
            .label(label)
            .size(15)
            .text_size(12)
            .on_toggle(move |v| Message::FlashGateToggled(which, v))
    };
    column![
        text("Options").size(14),
        gate(
            "Check EXPECTED-IDENTs before programming",
            FlashGate::Idents,
            o.check_idents
        ),
        gate(
            "Run checkProgrammingPreconditions",
            FlashGate::Preconditions,
            o.check_preconditions
        ),
        gate(
            "Run checkProgrammingDependencies",
            FlashGate::Dependencies,
            o.check_dependencies
        ),
        gate(
            "Quiet the bus while programming (ControlDTCSetting / CommunicationControl)",
            FlashGate::QuietTheBus,
            o.quiet_the_bus
        ),
        gate(
            "Clear emission DTCs (OBD $04) if the readiness code blocks programming",
            FlashGate::ClearEmissionDtcs,
            o.clear_emission_dtcs
        ),
        gate(
            "Reset the module when the flash finishes",
            FlashGate::ResetAfter,
            o.reset_after
        ),
        row![
            text("SecurityAccess level (hex):")
                .width(Length::Fixed(220.0))
                .size(12),
            text_input("11", &o.security_level)
                .on_input(Message::FlashSecurityLevelChanged)
                .size(13)
                .width(Length::Fixed(80.0)),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    ]
    .spacing(4)
    .into()
}

fn validation_section<'a>(state: &'a State, candidate: &'a FlashCandidate) -> Element<'a, Message> {
    let v = validate(state, candidate);
    let mut col = Column::new().spacing(3);
    for e in &v.errors {
        col = col.push(danger(
            text(format!("blocked: {e}"))
                .size(12)
                .wrapping(text::Wrapping::WordOrGlyph),
        ));
    }
    for w in &v.warnings {
        col = col.push(
            text(format!("warning: {w}"))
                .size(12)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    if v.is_ok() && v.warnings.is_empty() {
        col = col.push(text("Validated — the container matches this module.").size(12));
    }
    col.into()
}

fn action_row<'a>(state: &'a State, candidate: &'a FlashCandidate) -> Element<'a, Message> {
    if state.flash_run.is_running() {
        return text("Flashing — do not disturb the connection or turn the ignition off.")
            .size(13)
            .into();
    }

    let ready = validate(state, candidate).is_ok() && !state.status.is_busy();
    if !state.flash_confirm {
        return button(text("Flash…").size(13))
            .on_press_maybe(ready.then_some(Message::StageFlash))
            .into();
    }

    let warning = format!(
        "About to write {} to {} over {}. Interrupting a flash can leave the module \
         unable to start. Keep the ignition on and the battery supported.",
        human_bytes(candidate.plan.total_payload_bytes()),
        state.selected_bv.as_deref().unwrap_or("this module"),
        state.interface_kind.label(),
    );
    column![
        danger(text(warning).size(13).wrapping(text::Wrapping::WordOrGlyph)),
        row![
            button(text("Confirm flash").size(13))
                .on_press_maybe(ready.then_some(Message::ConfirmFlash)),
            button(text("Cancel").size(13)).on_press(Message::CancelFlash),
        ]
        .spacing(6),
    ]
    .spacing(6)
    .into()
}

fn run_section(state: &State) -> Element<'_, Message> {
    match &state.flash_run {
        FlashRunState::Idle => text("").into(),
        run => {
            let mut col = Column::new().spacing(4);
            col = col.push(rule::horizontal(1));
            col = col.push(text(run.label()).size(13));
            if let Some(fraction) = run.fraction() {
                col = col.push(progress_bar(0.0..=1.0, fraction).girth(Length::Fixed(12.0)));
            }
            col.into()
        }
    }
}

fn danger<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .style(container::danger)
        .padding(Padding::from([2, 8]))
        .into()
}

fn kind_label(kind: StepKind) -> &'static str {
    match kind {
        StepKind::Driver => "flash driver",
        StepKind::Erase => "erase",
        StepKind::Download => "download",
        StepKind::EraseAndDownload => "erase + download",
    }
}

fn human_bytes(n: usize) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        _ if n < 1024 * 1024 => format!("{:.1} KiB", n as f64 / 1024.0),
        _ => format!("{:.2} MiB", n as f64 / (1024.0 * 1024.0)),
    }
}

/// One-line rendering of a progress report, for the status line and the log.
fn progress_phase(p: &Progress) -> String {
    match p {
        Progress::CheckingIdents => "Checking expected idents…".into(),
        Progress::CheckingPreconditions => "Checking programming preconditions…".into(),
        Progress::ClearingEmissionDtcs => "Clearing emission DTCs (OBD mode $04)…".into(),
        Progress::QuietingTheBus => "Quieting the bus — DTC storing off, transmitters off…".into(),
        Progress::EnteringProgrammingSession => "Entering the programming session…".into(),
        Progress::Authenticating => "SecurityAccess…".into(),
        Progress::WritingFingerprint => "Writing the fingerprint…".into(),
        Progress::Step {
            index,
            total,
            block,
        } => format!("Block {}/{total} — {block}", index + 1),
        Progress::Erasing { block } => format!("Erasing {block}…"),
        Progress::Transferring { block, sent, total } => {
            format!("Transferring {block} — {sent} / {total} bytes")
        }
        Progress::Checking { block } => format!("Checking {block}…"),
        Progress::VerifyingDependencies => "Verifying programming dependencies…".into(),
        Progress::Resetting => "Resetting the module…".into(),
        Progress::RestoringTheBus => "Restoring the bus — DTC storing on, transmitters on…".into(),
        Progress::Complete => "Complete".into(),
    }
}

// ─── Ops ────────────────────────────────────────────────────────────────────

pub fn browse() -> Task<Message> {
    Task::future(async {
        let handle = rfd::AsyncFileDialog::new()
            .set_title("Pick an FRF or ODX flash container")
            .add_filter("Flashware", &["frf", "odx"])
            .add_filter("All files", &["*"])
            .pick_file()
            .await;
        Message::FlashFilePicked(handle.map(|h| h.path().to_path_buf()))
    })
}

/// A file was picked — decrypt and parse it off the UI thread.
pub fn file_picked(state: &mut State, path: PathBuf) -> Task<Message> {
    state.flash_file = path.display().to_string();
    state.flash_candidates.clear();
    state.selected_flash = None;
    state.flash_load_error = None;
    state.flash_confirm = false;
    state.flash_loading = true;
    state.log(format!("Reading flashware {}…", path.display()));
    Task::future(async move {
        let result = tokio::task::spawn_blocking(move || load_containers(&path))
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);
        Message::FlashContainersLoaded(result)
    })
}

pub fn handle_loaded(
    state: &mut State,
    result: Result<Vec<FlashCandidate>, String>,
) -> Task<Message> {
    state.flash_loading = false;
    match result {
        Ok(candidates) => {
            // Prefer the container built for the module that is open; an FRF
            // carrying several is otherwise a coin flip.
            let preferred = state.selected_bv.as_deref().and_then(|bv| {
                candidates
                    .iter()
                    .position(|c| c.plan.base_variant() == Some(bv))
            });
            state.selected_flash = preferred.or(Some(0));
            state.log(format!(
                "Flashware: {} container(s); selected {}",
                candidates.len(),
                candidates[state.selected_flash.unwrap_or(0)].plan.container,
            ));
            state.flash_candidates = candidates;
        }
        Err(e) => {
            state.flash_load_error = Some(e.clone());
            state.log(format!("Flashware load failed: {e}"));
        }
    }
    Task::none()
}

/// "Confirm flash" — hand the plan to the transport actor and stream progress.
///
/// The whole plan runs inside one `Command::Flash`: the programming session
/// and SecurityAccess do not survive another command re-entering a session.
pub fn start_flash(state: &mut State) -> Task<Message> {
    state.flash_confirm = false;

    let Some(index) = state.selected_flash else {
        return Task::none();
    };
    // Re-validate rather than trusting the button: an option toggled after
    // staging could have invalidated it.
    let staged = state.flash_candidates.get(index).map(|candidate| {
        (
            candidate.plan.clone(),
            candidate.plan.container.clone(),
            validate(state, candidate),
        )
    });
    let Some((plan, container, validation)) = staged else {
        return Task::none();
    };
    if !validation.is_ok() {
        state.log(format!("Flash blocked: {}", validation.errors.join("; ")));
        return Task::none();
    }
    let (Some(handle), Some(services)) =
        (state.session_handle.clone(), state.session.services.clone())
    else {
        state.log("Flash blocked: not connected");
        return Task::none();
    };

    // The same writes every other tab sends before a protected operation,
    // here as the programming session's WRITE_FINGERPRINT step.
    let fingerprint = match flash_fingerprint(&state.workshop_code) {
        Ok(writes) => writes,
        Err(e) => {
            state.log(format!("Flash blocked: {e}"));
            return Task::none();
        }
    };
    let mut options = state.flash_options.to_exec();
    options.fingerprint = fingerprint;
    state.status = Status::Flashing;
    state.flash_run = FlashRunState::Running {
        phase: "Starting…".into(),
        sent: 0,
        total: 0,
    };
    state.log(format!(
        "Fingerprint: {}",
        flash_fingerprint_summary(&options.fingerprint)
    ));
    state.log(format!(
        "Flashing {container} — {} block(s), {}, security level 0x{:02X}",
        plan.steps.len(),
        human_bytes(plan.total_payload_bytes()),
        options.security_level,
    ));

    // Two tasks: the progress stream ends when the actor drops the sender at
    // the end of the command, the future carries the outcome.
    let (progress_tx, progress_rx) = mpsc::unbounded_channel();
    Task::batch([
        Task::stream(UnboundedReceiverStream::new(progress_rx)).map(Message::FlashProgress),
        Task::future(async move {
            let result = handle
                .flash(plan, (*services).clone(), options, progress_tx)
                .await;
            Message::FlashDone(result)
        }),
    ])
}

pub fn handle_progress(state: &mut State, progress: Progress) -> Task<Message> {
    // The progress stream and the outcome future are separate iced tasks, so
    // a report queued behind the reply can still arrive after it. Once the
    // run is terminal, nothing may put it back into `Running`.
    if !state.flash_run.is_running() {
        return Task::none();
    }
    let phase = progress_phase(&progress);
    let (sent, total) = match &progress {
        Progress::Transferring { sent, total, .. } => (*sent, *total),
        _ => {
            // Every phase but the byte counter is worth a log line; logging
            // each chunk would be tens of thousands of them.
            state.log(format!("Flash: {phase}"));
            (0, 0)
        }
    };
    state.flash_run = FlashRunState::Running { phase, sent, total };
    Task::none()
}

pub fn handle_done(state: &mut State, result: Result<(), String>) -> Task<Message> {
    match result {
        Ok(()) => {
            state.flash_run = FlashRunState::Complete;
            state.status = Status::Connected;
            state.log("Flash complete — the module is programmed");
        }
        Err(e) => {
            state.flash_run = FlashRunState::Error(e.clone());
            state.status = Status::Error(e.clone());
            state.log(format!("Flash failed: {e}"));
        }
    }
    Task::none()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `mcd-flash`'s tracked synthetic container — always present, so this
    /// runs on a clean checkout.
    const LEGACY_FIXTURE: &str = "../mcd-flash/tests/fixtures/legacy.odx";

    /// Real flashware, alongside the two repos. Absent on a clean checkout.
    const FRF_DIR: &str = "../../../frf";

    #[test]
    fn a_bare_odx_loads_as_one_candidate() {
        let candidates = load_containers(Path::new(LEGACY_FIXTURE)).unwrap();
        let [only] = candidates.as_slice() else {
            panic!("expected one container, got {}", candidates.len());
        };
        assert_eq!(only.source, "legacy.odx");
        assert_eq!(only.plan.base_variant(), Some("BV_TestUDS"));
        assert!(!only.plan.steps.is_empty());
    }

    #[test]
    fn a_file_that_is_not_a_container_is_refused_by_name() {
        let err = load_containers(Path::new("Cargo.toml")).unwrap_err();
        assert!(err.contains("Cargo.toml"), "{err}");
    }

    /// Every local FRF decrypts, yields at least one ODX-F container, and
    /// each container reduces to a plan with blocks to flash.
    #[test]
    fn real_frfs_decrypt_into_plans() {
        let Ok(entries) = std::fs::read_dir(FRF_DIR) else {
            println!("SKIPPED: no {FRF_DIR} directory");
            return;
        };
        let mut checked = 0usize;
        for entry in entries.flatten() {
            let path = entry.path();
            if !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("frf"))
            {
                continue;
            }
            let candidates =
                load_containers(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            for c in &candidates {
                assert!(
                    !c.plan.steps.is_empty(),
                    "{} / {}: no steps",
                    path.display(),
                    c.source
                );
                assert!(
                    c.plan.total_payload_bytes() > 0,
                    "{} / {}: nothing to transfer",
                    path.display(),
                    c.source
                );
            }
            checked += 1;
        }
        if checked == 0 {
            println!("SKIPPED: no .frf files in {FRF_DIR}");
        }
    }

    /// A real container, validated against the module its own `LAYER-REFS`
    /// name, using that module's real service catalog. This is the whole tab
    /// gate end to end; it needs both a data set and flashware, and says so
    /// when either is missing.
    #[test]
    fn a_real_container_validates_against_its_own_module() {
        use std::sync::Arc;

        use mcd_db::index::McdIndex;

        let index = match std::env::var("MCD_ROOT").ok() {
            Some(dir) => McdIndex::scan(&dir).unwrap(),
            None => {
                let zip = Path::new("../../dist/MCD_Data_Output.zip");
                if !zip.exists() {
                    println!("SKIPPED: no MCD_ROOT and no dist/MCD_Data_Output.zip");
                    return;
                }
                McdIndex::open_zip(zip).unwrap()
            }
        };

        let Some(frf) = std::fs::read_dir(FRF_DIR).ok().and_then(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("frf")))
        }) else {
            println!("SKIPPED: no .frf in {FRF_DIR}");
            return;
        };

        let candidates = load_containers(&frf).unwrap();
        let candidate = &candidates[0];
        let Some(target) = candidate.plan.base_variant().map(str::to_owned) else {
            println!("SKIPPED: {} names no base variant", frf.display());
            return;
        };

        // The same base variant appears on many platforms; any catalog that
        // carries the programming services will do.
        let services = index.platforms.values().find_map(|platform| {
            let bv = platform.base_variants.get(&target)?;
            let file = bv.load_services()?.ok()?;
            mcd_flash::supports_programming(&file).then_some(file)
        });
        let Some(services) = services else {
            println!(
                "SKIPPED: this data set has no programmable {target} — re-run                  `just package-data`"
            );
            return;
        };

        // `channel` hands out a handle without opening any hardware; the
        // receiver only has to outlive the check.
        let (handle, _rx) = crate::transport::channel();
        let mut state = State {
            selected_bv: Some(target),
            session_handle: Some(handle),
            ..State::default()
        };
        state.session.services = Some(Arc::new(services));

        let result = validate(&state, candidate);
        assert!(
            result.is_ok(),
            "{} / {} should validate: {:?}",
            frf.display(),
            candidate.source,
            result.errors
        );
    }

    #[test]
    fn byte_counts_read_in_the_right_unit() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(1023), "1023 B");
        assert_eq!(human_bytes(1024), "1.0 KiB");
        assert_eq!(human_bytes(1024 * 1024), "1.00 MiB");
    }

    #[test]
    fn a_transfer_report_carries_its_byte_counts() {
        let progress = Progress::Transferring {
            block: "BLOCK_ASW1".into(),
            sent: 512,
            total: 2048,
        };
        assert_eq!(
            progress_phase(&progress),
            "Transferring BLOCK_ASW1 — 512 / 2048 bytes"
        );
        // Steps are reported one-based, the plan indexes them from zero.
        assert_eq!(
            progress_phase(&Progress::Step {
                index: 0,
                total: 3,
                block: "BLOCK_CBOOT".into(),
            }),
            "Block 1/3 — BLOCK_CBOOT"
        );
    }
}
