//! The `update` reducer — routes each [`Message`] to its handler. Most arms
//! either set a `State` field directly or delegate to a feature module in
//! `tabs` (or `connect`).

use std::path::PathBuf;
use std::sync::Arc;

use iced::Task;

use mcd_db::index::McdIndex;

use crate::connect;
use crate::message::Message;
use crate::security;
use crate::state::{LoginState, State, Status};
use crate::tabs::{basic_settings, dids, dtcs, flash, installation, output_tests, records};
use crate::transport;

/// Open an `McdIndex` off the UI thread and deliver it as `IndexLoaded`.
pub fn load_index<E: std::fmt::Display + Send + 'static>(
    open: impl FnOnce() -> Result<McdIndex, E> + Send + 'static,
) -> Task<Message> {
    Task::future(async move {
        let result = tokio::task::spawn_blocking(open)
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r.map_err(|e| e.to_string()))
            .map(Arc::new);
        Message::IndexLoaded(result)
    })
}

/// Native file picker; `filters` are `(label, extensions)`, "All files" is
/// appended. `wrap` turns the pick (or cancel) into the message.
pub fn pick_file(
    title: &'static str,
    filters: &'static [(&'static str, &'static [&'static str])],
    wrap: fn(Option<PathBuf>) -> Message,
) -> Task<Message> {
    Task::future(async move {
        let mut dialog = rfd::AsyncFileDialog::new().set_title(title);
        for (label, extensions) in filters {
            dialog = dialog.add_filter(*label, extensions);
        }
        let handle = dialog.add_filter("All files", &["*"]).pick_file().await;
        wrap(handle.map(|h| h.path().to_path_buf()))
    })
}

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
            load_index(move || McdIndex::scan(&path))
        }
        Message::IndexLoaded(Ok(idx)) => {
            state.platforms = idx.platforms.keys().cloned().collect();
            state.index = Some(idx);
            if let Some(first) = state.platforms.first().cloned() {
                state.set_platform(first);
            }
            state.log(format!(
                "Loaded {} — {} platform(s); {} base variant(s) on {}",
                state.data_label(),
                state.platforms.len(),
                state.base_variants.len(),
                state.selected_platform.as_deref().unwrap_or("?"),
            ));
            Task::none()
        }
        Message::IndexLoaded(Err(e)) => {
            state.status = Status::Error(format!("Index scan failed: {e}"));
            state.log(format!("Index scan failed: {e}"));
            Task::none()
        }

        Message::PlatformChosen(p) => {
            state.set_platform(p);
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
        Message::BrowseFakePath => pick_file(
            "Pick fake-CAN fixture",
            &[("CAN fixtures", &["can"])],
            Message::FakePathPicked,
        ),
        Message::FakePathPicked(None) => Task::none(),
        Message::FakePathPicked(Some(p)) => {
            state.fake_path = p.display().to_string();
            Task::none()
        }

        Message::DoIpHostChanged(s) => {
            state.doip.host = s;
            Task::none()
        }
        Message::DiscoverDoIp => {
            state.doip.scanning = true;
            state.log("Scanning for DoIP entities …");
            Task::future(async { Message::DoIpDiscovered(transport::discover_doip().await) })
        }
        Message::DoIpDiscovered(result) => {
            state.doip.scanning = false;
            match result {
                Ok(entities) => {
                    state.log(format!("DoIP scan: {} entit(ies)", entities.len()));
                    // A single hit is unambiguous, so save the user a click.
                    if let [only] = entities.as_slice() {
                        state.doip.host = only.host.clone();
                    }
                    state.doip.entities = entities;
                }
                Err(e) => state.log(format!("DoIP scan failed: {e}")),
            }
            Task::none()
        }
        Message::DoIpEntityChosen(entity) => {
            state.doip.host = entity.host;
            Task::none()
        }

        Message::Connect => connect::connect(state),
        Message::ConnectResult(r) => connect::handle_connect_result(state, r),

        Message::TabChanged(t) => {
            state.tab = t;
            // A staged write or flash only makes sense on the tab it was
            // staged from.
            state.write_confirm = None;
            state.flash.confirm = false;
            Task::none()
        }

        Message::PaneResized(ev) => {
            state.split.0.resize(ev.split, ev.ratio);
            Task::none()
        }

        Message::FilterChanged(which, value) => {
            state.catalog_mut(which).filter = value;
            Task::none()
        }
        Message::Selected(which, id) => {
            state.select_entry(which, id);
            Task::none()
        }
        Message::InputChanged(which, param_index, value) => {
            state.catalog_mut(which).inputs.insert(param_index, value);
            // Editing a value invalidates an already-staged write.
            state.write_confirm = None;
            Task::none()
        }

        Message::ReadDid(did) => dids::read_did(state, did),
        Message::DidReadResult(r) => dids::handle_did_read(state, r),

        Message::ReadDtcs => dtcs::read_dtcs(state),
        Message::DtcReadResult(r) => dtcs::handle_dtc_read(state, r),
        Message::DtcFilterChanged(f) => {
            state.dtc.filter = f;
            Task::none()
        }
        Message::ClearDtcs(idx) => dtcs::clear_dtcs(state, idx),
        Message::StageClearDtcs(idx) => {
            state.dtc.clear_confirm = Some(idx);
            Task::none()
        }
        Message::CancelClearDtcs => {
            state.dtc.clear_confirm = None;
            Task::none()
        }
        Message::ClearDtcsResult { result, reconnect } => {
            dtcs::handle_dtc_clear(state, result, reconnect)
        }

        Message::ReadRecord(kind, did) => records::read_record(state, kind, did),
        Message::RecordReadResult { kind, result } => {
            records::handle_record_read(state, kind, result)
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

        Message::StartRoutine(rid) => basic_settings::start_routine(state, rid),
        Message::StopRoutine(rid) => basic_settings::stop_routine(state, rid),
        Message::PollRoutineTick => basic_settings::poll_routine_tick(state),
        Message::RoutineStartResult(r) => basic_settings::handle_routine_start(state, r),
        Message::RoutineStopResult(r) => basic_settings::handle_routine_stop(state, r),
        Message::RoutineResultsTick(r) => basic_settings::handle_routine_results(state, r),

        Message::RunOutputTest(did) => output_tests::run_output_test(state, did),
        Message::StopOutputTest(did) => output_tests::stop_output_test(state, did),
        Message::OutputTestRunResult(r) => output_tests::handle_output_test_run(state, r),
        Message::OutputTestStopResult(r) => output_tests::handle_output_test_stop(state, r),

        Message::ReadInstallationList => installation::read_list(state),
        Message::InstallationListResult(r) => installation::handle_read(state, r),
        Message::InstallShowAllToggled(v) => {
            state.install.show_all = v;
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
            state.flash.selected = Some(idx);
            state.flash.confirm = false;
            Task::none()
        }
        Message::FlashGateToggled(gate, value) => {
            *gate.flag_mut(&mut state.flash.options.exec) = value;
            // Relaxing a safety gate must not ride in on an earlier confirm.
            state.flash.confirm = false;
            Task::none()
        }
        Message::FlashSecurityLevelChanged(s) => {
            state.flash.options.security_level = s;
            state.flash.confirm = false;
            Task::none()
        }
        Message::StageFlash => {
            state.flash.confirm = true;
            Task::none()
        }
        Message::CancelFlash => {
            state.flash.confirm = false;
            Task::none()
        }
        Message::ConfirmFlash => flash::start_flash(state),
        Message::FlashProgress(p) => flash::handle_progress(state, p),
        Message::FlashDone(r) => flash::handle_done(state, r),

        Message::ClearLog => {
            state.log.clear();
            Task::none()
        }
        Message::Trace(line) => {
            state.push_log(line);
            Task::none()
        }
        Message::ShowLogToggled(on) => {
            state.show_log = on;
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
