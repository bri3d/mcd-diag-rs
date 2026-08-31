//! The `update` reducer — routes each [`Message`] to its handler. Most arms
//! either set a `State` field directly or delegate to a feature module in
//! `tabs` (or `connect`).

use std::sync::Arc;

use iced::Task;

use mcd_db::index::McdIndex;

use crate::connect;
use crate::message::Message;
use crate::security;
use crate::state::{
    default_base_variant, FlashGate, LoginState, OutputTestRunState, RecordKind, RoutineRunState,
    State, Status,
};
use crate::tabs::{basic_settings, dids, dtcs, flash, installation, output_tests, records};
use crate::transport;

pub fn update(state: &mut State, message: Message) -> Task<Message> {
    match message {
        Message::McdRootChanged(s) => {
            state.mcd_root_input = s;
            Task::none()
        }
        Message::BrowseMcdRoot => Task::future(async {
            let handle = rfd::AsyncFileDialog::new()
                .set_title("Select MCD_Data_Output directory")
                .pick_folder()
                .await;
            Message::McdRootPicked(handle.map(|h| h.path().to_path_buf()))
        }),
        Message::McdRootPicked(None) => Task::none(),
        Message::McdRootPicked(Some(path)) => {
            state.mcd_root_input = path.display().to_string();
            state.log(format!("Scanning {}…", path.display()));
            Task::future(async move {
                let result = tokio::task::spawn_blocking(move || McdIndex::scan(&path))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map_err(|e| e.to_string()))
                    .map(Arc::new);
                Message::IndexLoaded(result)
            })
        }
        Message::IndexLoaded(Ok(idx)) => {
            state.platforms = idx.platforms.keys().cloned().collect();
            state.selected_platform = state.platforms.first().cloned();
            state.base_variants = state
                .selected_platform
                .as_ref()
                .and_then(|p| idx.platforms.get(p))
                .map(|p| p.base_variants.keys().cloned().collect())
                .unwrap_or_default();
            state.selected_bv = default_base_variant(&state.base_variants);
            state.sync_bv_combo();
            state.log(format!(
                "Loaded {} — {} platform(s); {} base variant(s) on {}",
                idx.source.describe(),
                idx.platforms.len(),
                state.base_variants.len(),
                state.selected_platform.as_deref().unwrap_or("?"),
            ));
            state.index = Some(idx);
            Task::none()
        }
        Message::IndexLoaded(Err(e)) => {
            state.status = Status::Error(format!("Index scan failed: {e}"));
            state.log(format!("Index scan failed: {e}"));
            Task::none()
        }

        Message::PlatformChosen(p) => {
            state.base_variants = state
                .index
                .as_ref()
                .and_then(|idx| idx.platforms.get(&p))
                .map(|pf| pf.base_variants.keys().cloned().collect())
                .unwrap_or_default();
            state.selected_platform = Some(p);
            state.selected_bv = default_base_variant(&state.base_variants);
            state.sync_bv_combo();
            Task::none()
        }
        Message::BvChosen(bv) => {
            state.selected_bv = Some(bv);
            Task::none()
        }

        Message::InterfaceKindChanged(k) => {
            state.interface_kind = k;
            Task::none()
        }
        Message::J2534DllChanged(s) => {
            state.j2534_dll_path = s;
            Task::none()
        }
        Message::StminChanged(s) => {
            state.stmin_input = s;
            Task::none()
        }
        Message::FakePathChanged(s) => {
            state.fake_path = s;
            Task::none()
        }
        Message::BrowseFakePath => Task::future(async {
            let handle = rfd::AsyncFileDialog::new()
                .set_title("Pick fake-CAN fixture")
                .add_filter("CAN fixtures", &["can"])
                .add_filter("All files", &["*"])
                .pick_file()
                .await;
            Message::FakePathPicked(handle.map(|h| h.path().to_path_buf()))
        }),
        Message::FakePathPicked(None) => Task::none(),
        Message::FakePathPicked(Some(p)) => {
            state.fake_path = p.display().to_string();
            Task::none()
        }

        Message::DoIpHostChanged(s) => {
            state.doip_host = s;
            Task::none()
        }
        Message::DiscoverDoIp => {
            state.doip_scanning = true;
            state.log("Scanning for DoIP entities …");
            Task::future(async { Message::DoIpDiscovered(transport::discover_doip().await) })
        }
        Message::DoIpDiscovered(result) => {
            state.doip_scanning = false;
            match result {
                Ok(entities) => {
                    state.log(format!("DoIP scan: {} entit(ies)", entities.len()));
                    // A single hit is unambiguous, so save the user a click.
                    if let [only] = entities.as_slice() {
                        state.doip_host = only.host.clone();
                    }
                    state.doip_entities = entities;
                }
                Err(e) => state.log(format!("DoIP scan failed: {e}")),
            }
            Task::none()
        }
        Message::DoIpEntityChosen(entity) => {
            state.doip_host = entity.host;
            Task::none()
        }

        Message::Connect => connect::connect(state),
        Message::ConnectResult(r) => connect::handle_connect_result(state, r),

        Message::TabChanged(t) => {
            state.tab = t;
            // A staged write or flash only makes sense on the tab it was
            // staged from.
            state.write_confirm = None;
            state.flash_confirm = false;
            Task::none()
        }

        Message::PaneResized(ev) => {
            state.split.0.resize(ev.split, ev.ratio);
            Task::none()
        }

        Message::DidSelected(did) => {
            state.selected_did = Some(did);
            state.did_decode.clear();
            state.did_decode_raw = None;
            Task::none()
        }
        Message::ReadDid(did) => dids::read_did(state, did),
        Message::DidReadResult(r) => dids::handle_did_read(state, r),

        Message::ReadDtcs => dtcs::read_dtcs(state),
        Message::DtcReadResult(r) => dtcs::handle_dtc_read(state, r),
        Message::DtcFilterChanged(f) => {
            state.dtc_filter = f;
            Task::none()
        }
        Message::ClearDtcs(idx) => dtcs::clear_dtcs(state, idx),
        Message::StageClearDtcs(idx) => {
            state.clear_confirm = Some(idx);
            Task::none()
        }
        Message::CancelClearDtcs => {
            state.clear_confirm = None;
            Task::none()
        }
        Message::ClearDtcsResult { result, reconnect } => {
            dtcs::handle_dtc_clear(state, result, reconnect)
        }

        Message::DidFilterChanged(s) => {
            state.did_filter = s;
            Task::none()
        }

        Message::AdaptFilterChanged(s) => {
            state.adapt_filter = s;
            Task::none()
        }
        Message::AdaptSelected(did) => {
            state.selected_adapt = Some(did);
            state.adapt_decode.clear();
            state.adapt_decode_raw = None;
            // Inputs are keyed by parameter index — meaningless until re-read.
            state.adapt_inputs.clear();
            state.write_confirm = None;
            Task::none()
        }
        Message::ReadAdapt(did) => records::read_adapt(state, did),
        Message::AdaptReadResult(r) => records::handle_record_read(state, RecordKind::Adapt, r),

        Message::CodingFilterChanged(s) => {
            state.coding_filter = s;
            Task::none()
        }
        Message::CodingSelected(did) => {
            state.selected_coding = Some(did);
            state.coding_decode.clear();
            state.coding_decode_raw = None;
            state.coding_inputs.clear();
            state.write_confirm = None;
            Task::none()
        }
        Message::ReadCoding(did) => records::read_coding(state, did),
        Message::CodingReadResult(r) => records::handle_record_read(state, RecordKind::Coding, r),

        Message::RecordInputChanged {
            kind,
            param_index,
            value,
        } => {
            state.record_inputs_mut(kind).insert(param_index, value);
            // Editing a value invalidates an already-staged write.
            state.write_confirm = None;
            Task::none()
        }
        Message::WorkshopCodeChanged(s) => {
            state.workshop_code = s;
            state.write_confirm = None;
            Task::none()
        }
        Message::LoginCodeChanged(s) => {
            state.login_code = s;
            // Editing the code invalidates an established login.
            state.login = LoginState::Idle;
            state.write_confirm = None;
            Task::none()
        }
        Message::SecurityLogin => security::login(state),
        Message::SecurityLoginResult { code, result } => {
            security::handle_login_result(state, code, result)
        }
        Message::WriteRecord(kind) => records::prepare_write(state, kind),
        Message::ConfirmWriteRecord => records::write_record(state),
        Message::CancelWriteRecord => {
            state.write_confirm = None;
            Task::none()
        }
        Message::WriteRecordResult { kind, did, result } => {
            records::handle_write_result(state, kind, did, result)
        }

        Message::FetchFreezeFrame(dtc) => dtcs::fetch_freeze_frame(state, dtc),
        Message::FreezeFrameResult { dtc_24, result } => {
            dtcs::handle_freeze_frame(state, dtc_24, result)
        }

        Message::BsFilterChanged(s) => {
            state.bs_filter = s;
            Task::none()
        }
        Message::RoutineSelected(rid) => {
            state.selected_routine = Some(rid);
            state.routine_decode.clear();
            state.routine_decode_raw = None;
            // Re-seed inputs from the request structure's database defaults:
            // `PHYS-CONST` parameters get their fixed default, plain `VALUE`
            // parameters are left blank for the user to enter.
            state.routine_inputs = state
                .selected_routine_def()
                .and_then(|r| r.request.as_ref())
                .map(mcd_db::encode::prefill_defaults)
                .unwrap_or_default();
            // Don't auto-stop a poll mid-flight, but reset the lifecycle so a
            // fresh selection starts clean when nothing is polling.
            if state.polling_rid.is_none() {
                state.routine_run_state = RoutineRunState::Idle;
            }
            Task::none()
        }
        Message::RoutineInputChanged { param_index, value } => {
            state.routine_inputs.insert(param_index, value);
            Task::none()
        }
        Message::StartRoutine(rid) => basic_settings::start_routine(state, rid),
        Message::StopRoutine(rid) => basic_settings::stop_routine(state, rid),
        Message::PollRoutineTick => basic_settings::poll_routine_tick(state),
        Message::RoutineStartResult(r) => basic_settings::handle_routine_start(state, r),
        Message::RoutineStopResult(r) => basic_settings::handle_routine_stop(state, r),
        Message::RoutineResultsTick(r) => basic_settings::handle_routine_results(state, r),

        Message::OtFilterChanged(s) => {
            state.ot_filter = s;
            Task::none()
        }
        Message::OutputTestSelected(did) => {
            state.selected_test = Some(did);
            state.ot_response_raw = None;
            state.ot_run_state = OutputTestRunState::Idle;
            // Seed the editable fields from each parameter's DB default.
            state.ot_inputs = state
                .selected_test_def()
                .and_then(|t| t.control_data.as_ref())
                .map(mcd_db::encode::prefill_defaults)
                .unwrap_or_default();
            Task::none()
        }
        Message::OtInputChanged { param_index, value } => {
            state.ot_inputs.insert(param_index, value);
            Task::none()
        }
        Message::RunOutputTest(did) => output_tests::run_output_test(state, did),
        Message::StopOutputTest(did) => output_tests::stop_output_test(state, did),
        Message::OutputTestRunResult(r) => output_tests::handle_output_test_run(state, r),
        Message::OutputTestStopResult(r) => output_tests::handle_output_test_stop(state, r),

        Message::ReadInstallationList => installation::read_list(state),
        Message::InstallationListResult(r) => installation::handle_read(state, r),
        Message::InstallShowAllToggled(v) => {
            state.install_show_all = v;
            Task::none()
        }
        Message::InstallFilterChanged(s) => {
            state.install_filter = s;
            Task::none()
        }
        Message::ConnectToBaseVariant(bv) => {
            state.log(format!("Installation list: connecting to {bv}…"));
            state.selected_bv = Some(bv);
            connect::connect(state)
        }

        Message::BrowseFlashFile => flash::browse(),
        Message::FlashFilePicked(None) => Task::none(),
        Message::FlashFilePicked(Some(path)) => flash::file_picked(state, path),
        Message::FlashContainersLoaded(r) => flash::handle_loaded(state, r),
        Message::FlashCandidateChosen(idx) => {
            state.selected_flash = Some(idx);
            state.flash_confirm = false;
            Task::none()
        }
        Message::FlashGateToggled(gate, value) => {
            match gate {
                FlashGate::Idents => state.flash_options.check_idents = value,
                FlashGate::Preconditions => state.flash_options.check_preconditions = value,
                FlashGate::Dependencies => state.flash_options.check_dependencies = value,
                FlashGate::QuietTheBus => state.flash_options.quiet_the_bus = value,
                FlashGate::ClearEmissionDtcs => state.flash_options.clear_emission_dtcs = value,
                FlashGate::ResetAfter => state.flash_options.reset_after = value,
            }
            // Relaxing a safety gate must not ride in on an earlier confirm.
            state.flash_confirm = false;
            Task::none()
        }
        Message::FlashSecurityLevelChanged(s) => {
            state.flash_options.security_level = s;
            state.flash_confirm = false;
            Task::none()
        }
        Message::StageFlash => {
            state.flash_confirm = true;
            Task::none()
        }
        Message::CancelFlash => {
            state.flash_confirm = false;
            Task::none()
        }
        Message::ConfirmFlash => flash::start_flash(state),
        Message::FlashProgress(p) => flash::handle_progress(state, p),
        Message::FlashDone(r) => flash::handle_done(state, r),

        Message::ClearLog => {
            state.log.clear();
            Task::none()
        }
        // Not through `State::log`: that emits a `tracing` event, which the
        // trace layer would feed straight back.
        Message::Trace(line) => {
            state.push_log(line);
            Task::none()
        }
        Message::TraceToggled(on) => {
            crate::trace::set_enabled(on);
            state.log(if on {
                "Protocol log on — every request and response is shown"
            } else {
                "Protocol log off"
            });
            Task::none()
        }
    }
}
