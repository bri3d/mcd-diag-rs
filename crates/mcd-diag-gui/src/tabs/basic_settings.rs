//! Basic Settings tab — browse and run the ECU's `0x31` routines. While a
//! routine runs the GUI polls DID 0x0102 ("Basic Settings Status") at 200 ms,
//! not `31 03` RequestRoutineResults.

use iced::widget::{button, row, rule, scrollable, text, Column};
use iced::{Element, Length, Task};

use automotive::uds::RoutineControlType;

use mcd_db::codec::decode_structure_into;
use mcd_db::encode::encode_option_record;

use crate::fingerprint::{fingerprint_summary, fingerprint_writes};
use crate::message::Message;
use crate::state::{RoutineRunState, State};
use crate::util::hex_bytes;
use crate::widgets::{
    decoded_table, filter_bar, list_detail_tab, list_pane, security_login_row, value_input_rows,
    workshop_code_row, ListEntry,
};

// ─── View ───────────────────────────────────────────────────────────────────

pub fn view(state: &State) -> Element<'_, Message> {
    let Some(bs) = state.session.basic_settings.as_ref() else {
        return text(
            "(no Basic Settings published for this ECU variant — \
             try a different EV or check MCD_Data_Output/BasicSettings/...)",
        )
        .into();
    };

    let filter_lc = state.bs_filter.to_lowercase();

    let build_list = move || {
        let entries = bs
            .routines
            .iter()
            .map(|r| ListEntry {
                haystack: format!(
                    "{} {} 0x{:04X}",
                    r.long_name.as_deref().unwrap_or(""),
                    r.name,
                    r.rid
                )
                .to_lowercase(),
                // Primary line: the descriptive routine name (matches the
                // detail header). Secondary line: the STRUC long name, which
                // is often generic — show both so neither is hidden.
                label: format!("0x{:04X}  {}", r.rid, r.name),
                sublabel: r
                    .long_name
                    .as_deref()
                    .filter(|s| !s.is_empty() && *s != r.name)
                    .map(str::to_string),
                hint: format!(
                    "0x{:04X}  {}\n{}",
                    r.rid,
                    r.long_name.as_deref().unwrap_or(""),
                    r.name,
                ),
                selected: Some(r.rid) == state.selected_routine,
                select: Message::RoutineSelected(r.rid),
                read: None,
            })
            .collect();
        list_pane(
            entries,
            &filter_lc,
            false,
            "(no routines extracted for this variant)",
        )
    };
    let build_detail = move || match state.selected_routine {
        Some(rid) => routine_detail_view(state, rid),
        None => text("(pick a routine to inspect or execute)").into(),
    };

    list_detail_tab(
        &state.split,
        filter_bar(
            "name or RID hex",
            &state.bs_filter,
            Message::BsFilterChanged,
        ),
        build_list,
        build_detail,
    )
}

fn routine_detail_view(state: &State, rid: u32) -> Element<'_, Message> {
    let Some(routine) = state.selected_routine_def() else {
        return text(format!("RID 0x{rid:04X} not in current catalog")).into();
    };
    let mut col = Column::new().spacing(3);
    col = col.push(text(format!("0x{:04X} — {}", routine.rid, routine.name)).size(16));
    if let Some(ln) = routine.long_name.as_deref().filter(|s| !s.is_empty()) {
        col = col.push(text(ln).size(12));
    }
    col = col.push(rule::horizontal(1));

    // One input widget per VALUE request parameter (`value_input_for` skips
    // CODED-CONST / RESERVED).
    if let Some(req) = routine.request.as_ref() {
        for w in value_input_rows(req, &state.routine_inputs, |idx, value| {
            Message::RoutineInputChanged {
                param_index: idx,
                value,
            }
        }) {
            col = col.push(w);
        }
    }

    // Eligibility + option-record preview.
    let (eligible, option_hint): (bool, String) = match routine.request.as_ref() {
        None => (true, "(no option record)".into()),
        Some(s) => match encode_option_record(s, &state.routine_inputs) {
            // An empty struct, or one whose only parameters are the database's
            // empty `DOP_BYTEFIELDEmpty` placeholder, carries no option bytes.
            Ok(None) => (true, "(no option record)".into()),
            Ok(Some(bytes)) if bytes.is_empty() => (true, "(no option record)".into()),
            Ok(Some(bytes)) => (true, format!("option_record: {}", hex_bytes(&bytes))),
            Err(e) => (false, format!("needs user input: {e}")),
        },
    };
    col = col.push(text(option_hint).size(12));

    col = col.push(workshop_code_row(state));
    col = col.push(security_login_row(state));

    let busy =
        state.polling_rid.is_some() || matches!(state.routine_run_state, RoutineRunState::Starting);
    let connected = state.session.mwb.is_some();
    let can_start = eligible && connected && !busy;
    let can_stop = state.polling_rid == Some(rid)
        || matches!(
            state.routine_run_state,
            RoutineRunState::Running | RoutineRunState::Starting
        );

    let start_btn = button(text("Start").size(13))
        .on_press_maybe(can_start.then_some(Message::StartRoutine(rid)));
    let stop_btn =
        button(text("Stop").size(13)).on_press_maybe(can_stop.then_some(Message::StopRoutine(rid)));
    col = col.push(row![start_btn, stop_btn].spacing(6));
    col = col.push(text(format!("State: {}", state.routine_run_state.label())).size(12));

    if let Some(raw) = state.routine_decode_raw.as_ref() {
        col = col.push(rule::horizontal(1));
        col = col.push(text(format!("Raw ({} bytes): {}", raw.len(), hex_bytes(raw))).size(12));
    }
    if !state.routine_decode.is_empty() {
        col = col.push(rule::horizontal(1));
        col = col.push(decoded_table(&state.routine_decode, 12.0));
    }
    scrollable(col)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

// ─── Basic Settings Status (DID 0x0102) ─────────────────────────────────────

/// VW DID 0x0102 "Basic Settings Status" — MCD reads this (`22 01 02`) while
/// a routine runs, not `31 03` RequestRoutineResults.
const BASIC_SETTING_STATUS_DID: u16 = 0x0102;

/// Status byte bit 4 (`0x10`) set = the basic setting has finished.
const BASIC_SETTING_FINISHED_MASK: u8 = 0x10;

fn basic_setting_status_label(status: u8) -> String {
    match status {
        0x00 => "not started".into(),
        0x10 => "finished".into(),
        0xC0 => "running".into(),
        other => format!("0x{other:02X}"),
    }
}

// ─── Ops ────────────────────────────────────────────────────────────────────

pub fn start_routine(state: &mut State, rid: u32) -> Task<Message> {
    let Some(routine) = state.selected_routine_def().cloned() else {
        return Task::none();
    };
    if routine.rid != rid {
        return Task::none();
    }
    let option = match routine.request.as_ref() {
        Some(s) => match encode_option_record(s, &state.routine_inputs) {
            Ok(v) => v,
            Err(e) => {
                state.routine_run_state = RoutineRunState::Error(e.clone());
                state.log(format!("Start RID 0x{rid:04X} blocked: {e}"));
                return Task::none();
            }
        },
        None => None,
    };
    let Some(handle) = state.session_handle.clone() else {
        state.routine_run_state = RoutineRunState::Error("not connected".into());
        state.log(format!("Start RID 0x{rid:04X} blocked: not connected"));
        return Task::none();
    };
    // MCD writes the programmingDate + repair-shop code before starting a
    // basic-setting routine — `routine_call` sends them first.
    let fingerprint = match fingerprint_writes(&state.workshop_code) {
        Ok(fp) => fp,
        Err(e) => {
            state.routine_run_state = RoutineRunState::Error(e.clone());
            state.log(format!("Start RID 0x{rid:04X} blocked: {e}"));
            return Task::none();
        }
    };
    // Re-apply the SecurityAccess login (if any) in the routine's session.
    let login = state.login.code();
    state.polling_rid = Some(rid);
    state.routine_run_state = RoutineRunState::Starting;
    state.routine_decode.clear();
    state.routine_decode_raw = None;
    let hex_opt = option
        .as_deref()
        .map_or_else(|| "(none)".to_string(), hex_bytes);
    let login_note = match login {
        Some(code) => format!("security login (code {code}), "),
        None => String::new(),
    };
    state.log(format!(
        "Routine 0x{rid:04X} START — {login_note}fingerprint [{}], option_record: {hex_opt}",
        fingerprint_summary(&fingerprint),
    ));
    Task::future(async move {
        let result = handle
            .routine_call(
                RoutineControlType::Start,
                rid as u16,
                option,
                login,
                fingerprint,
            )
            .await;
        Message::RoutineStartResult(result)
    })
}

pub fn stop_routine(state: &mut State, rid: u32) -> Task<Message> {
    let Some(handle) = state.session_handle.clone() else {
        state.routine_run_state = RoutineRunState::Error("not connected".into());
        return Task::none();
    };
    state.polling_rid = None;
    state.log(format!("Routine 0x{rid:04X} STOP"));
    Task::future(async move {
        let result = handle
            .routine_call(RoutineControlType::Stop, rid as u16, None, None, Vec::new())
            .await;
        Message::RoutineStopResult(result.map(|_| ()))
    })
}

/// Poll the basic-setting status (DID 0x0102) while a routine runs.
pub fn poll_routine_tick(state: &mut State) -> Task<Message> {
    if state.polling_rid.is_none() {
        return Task::none();
    }
    let Some(handle) = state.session_handle.clone() else {
        return Task::none();
    };
    Task::future(async move {
        let result = handle.read_did(BASIC_SETTING_STATUS_DID).await;
        Message::RoutineResultsTick(result.map(Some))
    })
}

pub fn handle_routine_start(
    state: &mut State,
    result: Result<Option<Vec<u8>>, String>,
) -> Task<Message> {
    match result {
        Ok(payload) => {
            state.routine_run_state = RoutineRunState::Running;
            if let Some(bytes) = payload {
                state.log(format!(
                    "Start ack: {} byte(s) of immediate result",
                    bytes.len()
                ));
                decode_routine_result(state, &bytes);
            }
        }
        Err(e) => {
            state.routine_run_state = RoutineRunState::Error(e.clone());
            state.polling_rid = None;
            state.log(format!("Start failed: {e}"));
        }
    }
    Task::none()
}

pub fn handle_routine_stop(state: &mut State, result: Result<(), String>) -> Task<Message> {
    match result {
        Ok(_) => {
            state.routine_run_state = RoutineRunState::Stopped;
            state.log("Routine stopped");
        }
        Err(e) => {
            state.routine_run_state = RoutineRunState::Error(e.clone());
            state.log(format!("Stop failed: {e}"));
        }
    }
    Task::none()
}

pub fn handle_routine_results(
    state: &mut State,
    result: Result<Option<Vec<u8>>, String>,
) -> Task<Message> {
    match result {
        Ok(payload) => {
            // Byte 0 of the DID 0x0102 read is the status; polling stops once
            // the finished bit is set.
            let bytes = payload.unwrap_or_default();
            state.routine_decode.clear();
            state.routine_decode_raw = Some(bytes.clone());
            let status = bytes.first().copied().unwrap_or(0);
            let label = basic_setting_status_label(status);
            if status & BASIC_SETTING_FINISHED_MASK != 0 {
                state.routine_run_state = RoutineRunState::Finished(label.clone());
                state.polling_rid = None;
                state.log(format!(
                    "Basic setting finished — status 0x{status:02X} ({label})"
                ));
            } else {
                state.routine_run_state = RoutineRunState::Running;
            }
        }
        Err(e) => {
            state.routine_run_state = RoutineRunState::Error(e.clone());
            state.polling_rid = None;
            state.log(format!("Basic Settings Status poll failed: {e}"));
        }
    }
    Task::none()
}

fn decode_routine_result(state: &mut State, bytes: &[u8]) {
    state.routine_decode_raw = Some(bytes.to_vec());
    state.routine_decode.clear();
    let Some(routine) = state.selected_routine_def() else {
        return;
    };
    if let Some(result_struct) = routine.result.as_ref() {
        state.routine_decode = decode_structure_into(result_struct, bytes);
    }
}
