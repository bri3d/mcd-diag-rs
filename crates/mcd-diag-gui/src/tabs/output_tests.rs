//! Output Tests tab — browse and run the ECU's `0x2F` actuator tests.

use iced::widget::{button, row, rule, scrollable, text, Column};
use iced::{Element, Length, Task};

use mcd_db::encode::encode_option_record;

use crate::message::Message;
use crate::state::{OutputTestRunState, State};
use crate::util::hex_bytes;
use crate::widgets::{
    filter_bar, list_detail_tab, list_pane, security_login_row, value_input_rows, ListEntry,
};

// ─── View ───────────────────────────────────────────────────────────────────

pub fn view(state: &State) -> Element<'_, Message> {
    let Some(ot) = state.session.output_tests.as_ref() else {
        return text(
            "(no Output Tests published for this ECU variant — \
             try a different EV or check MCD_Data_Output/OutputTests/...)",
        )
        .into();
    };

    let filter_lc = state.ot_filter.to_lowercase();

    let build_list = move || {
        let entries = ot
            .tests
            .iter()
            .map(|t| ListEntry {
                haystack: format!(
                    "{} {} 0x{:04X}",
                    t.long_name.as_deref().unwrap_or(""),
                    t.name,
                    t.did
                )
                .to_lowercase(),
                // Primary line: the test name; secondary: the IO-control-data
                // STRUC long name (often generic) — show both.
                label: format!("0x{:04X}  {}", t.did, t.name),
                sublabel: t
                    .long_name
                    .as_deref()
                    .filter(|s| !s.is_empty() && *s != t.name)
                    .map(str::to_string),
                hint: format!(
                    "0x{:04X}  {}\n{}",
                    t.did,
                    t.name,
                    t.long_name.as_deref().unwrap_or(""),
                ),
                selected: Some(t.did) == state.selected_test,
                select: Message::OutputTestSelected(t.did),
                read: None,
            })
            .collect();
        list_pane(
            entries,
            &filter_lc,
            false,
            "(no output tests extracted for this variant)",
        )
    };
    let build_detail = move || match state.selected_test {
        Some(did) => output_test_detail_view(state, did),
        None => text("(pick an output test to inspect or run)").into(),
    };

    list_detail_tab(
        &state.split,
        filter_bar(
            "name or DID hex",
            &state.ot_filter,
            Message::OtFilterChanged,
        ),
        build_list,
        build_detail,
    )
}

fn output_test_detail_view(state: &State, did: u32) -> Element<'_, Message> {
    let Some(test) = state.selected_test_def() else {
        return text(format!("0x{did:04X} not in current catalog")).into();
    };
    let (did_hi, did_lo) = (((did >> 8) & 0xFF), did & 0xFF);

    let mut col = Column::new().spacing(3);
    col = col.push(text(format!("0x{:04X} — {}", test.did, test.name)).size(16));
    if let Some(ln) = test.long_name.as_deref().filter(|s| !s.is_empty()) {
        col = col.push(text(ln).size(12));
    }
    col = col.push(rule::horizontal(1));

    // One input widget per editable IO-control-data parameter.
    if let Some(cd) = test.control_data.as_ref() {
        for w in value_input_rows(cd, &state.ot_inputs, |idx, value| Message::OtInputChanged {
            param_index: idx,
            value,
        }) {
            col = col.push(w);
        }
    }

    // Eligibility + request-frame preview (`2F <DID> 03 <control_state>`).
    let (eligible, hint): (bool, String) = match test.control_data.as_ref() {
        None => (
            true,
            format!("request: 2F {did_hi:02X} {did_lo:02X} 03  (no control data)"),
        ),
        Some(cd) => match encode_option_record(cd, &state.ot_inputs) {
            Ok(None) => (true, format!("request: 2F {did_hi:02X} {did_lo:02X} 03")),
            Ok(Some(bytes)) => (
                true,
                format!(
                    "request: 2F {did_hi:02X} {did_lo:02X} 03 {}",
                    hex_bytes(&bytes)
                ),
            ),
            Err(e) => (false, format!("needs user input: {e}")),
        },
    };
    col = col.push(text(hint).size(12));

    col = col.push(security_login_row(state));

    // "Stop" stays available whenever connected — returning control to the
    // ECU is always safe.
    let busy = state.ot_run_state.is_busy();
    let connected = state.session.mwb.is_some();
    let can_run = eligible && connected && !busy;
    let can_stop = connected && !busy;

    let run_btn =
        button(text("Run").size(13)).on_press_maybe(can_run.then_some(Message::RunOutputTest(did)));
    let stop_btn = button(text("Stop (return to ECU)").size(13))
        .on_press_maybe(can_stop.then_some(Message::StopOutputTest(did)));
    col = col.push(row![run_btn, stop_btn].spacing(6));
    col = col.push(text(format!("State: {}", state.ot_run_state.label())).size(12));

    if let Some(raw) = state.ot_response_raw.as_ref() {
        col = col.push(rule::horizontal(1));
        col = col.push(
            text(format!(
                "ECU response ({} bytes): {}",
                raw.len(),
                hex_bytes(raw)
            ))
            .size(12),
        );
    }
    scrollable(col)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

// ─── Ops ────────────────────────────────────────────────────────────────────

/// "Run" — encode the IO-control-data and send the `0x2F` request.
///
/// Two request layouts (see `OutputTest::embeds_control_parameter`): an
/// embedded controlParameter is the encoded record's first byte and is split
/// back out; otherwise we prepend `0x03` (shortTermAdjustment).
pub fn run_output_test(state: &mut State, did: u32) -> Task<Message> {
    let Some(test) = state.selected_test_def().cloned() else {
        return Task::none();
    };
    if test.did != did {
        return Task::none();
    }
    // No control-data structure → run with an empty control state.
    let encoded = match test.control_data.as_ref() {
        Some(s) => match encode_option_record(s, &state.ot_inputs) {
            Ok(bytes) => bytes.unwrap_or_default(),
            Err(e) => {
                state.ot_run_state = OutputTestRunState::Error(e.clone());
                state.log(format!("Run output test 0x{did:04X} blocked: {e}"));
                return Task::none();
            }
        },
        None => Vec::new(),
    };
    let (control_parameter, control_state) = if test.embeds_control_parameter {
        match encoded.split_first() {
            Some((&cp, rest)) => (cp, rest.to_vec()),
            None => (0x03, Vec::new()),
        }
    } else {
        (0x03, encoded)
    };
    let Some(handle) = state.session_handle.clone() else {
        state.ot_run_state = OutputTestRunState::Error("not connected".into());
        state.log(format!(
            "Run output test 0x{did:04X} blocked: not connected"
        ));
        return Task::none();
    };
    // Re-apply the SecurityAccess login (if any) in the test's session.
    let login = state.login.code();
    state.ot_run_state = OutputTestRunState::Starting;
    state.ot_response_raw = None;
    let state_hex = if control_state.is_empty() {
        "(no control data)".to_string()
    } else {
        hex_bytes(&control_state)
    };
    let login_note = match login {
        Some(code) => format!("security login (code {code}), "),
        None => String::new(),
    };
    state.log(format!(
        "Output test 0x{did:04X} RUN — {login_note}2F {:02X} {:02X} {control_parameter:02X} {state_hex}",
        (did >> 8) & 0xFF,
        did & 0xFF,
    ));
    Task::future(async move {
        let result = handle
            .io_control(login, did as u16, control_parameter, control_state)
            .await;
        Message::OutputTestRunResult(result)
    })
}

/// "Stop" — send `0x2F <did> 0x00` (returnControlToECU).
pub fn stop_output_test(state: &mut State, did: u32) -> Task<Message> {
    let Some(handle) = state.session_handle.clone() else {
        state.ot_run_state = OutputTestRunState::Error("not connected".into());
        state.log(format!(
            "Stop output test 0x{did:04X} blocked: not connected"
        ));
        return Task::none();
    };
    state.ot_run_state = OutputTestRunState::Stopping;
    state.log(format!(
        "Output test 0x{did:04X} STOP — 2F {:02X} {:02X} 00",
        (did >> 8) & 0xFF,
        did & 0xFF,
    ));
    Task::future(async move {
        let result = handle.io_control(None, did as u16, 0x00, Vec::new()).await;
        Message::OutputTestStopResult(result)
    })
}

pub fn handle_output_test_run(state: &mut State, result: Result<Vec<u8>, String>) -> Task<Message> {
    match result {
        Ok(echo) => {
            state.ot_run_state = OutputTestRunState::Running;
            state.log(format!(
                "Output test running — ECU echo: {}",
                if echo.is_empty() {
                    "(none)".into()
                } else {
                    hex_bytes(&echo)
                },
            ));
            state.ot_response_raw = Some(echo);
        }
        Err(e) => {
            state.ot_run_state = OutputTestRunState::Error(e.clone());
            state.log(format!("Output test run failed: {e}"));
        }
    }
    Task::none()
}

pub fn handle_output_test_stop(
    state: &mut State,
    result: Result<Vec<u8>, String>,
) -> Task<Message> {
    match result {
        Ok(echo) => {
            state.ot_run_state = OutputTestRunState::Stopped;
            state.ot_response_raw = Some(echo);
            state.log("Output test stopped — control returned to ECU");
        }
        Err(e) => {
            state.ot_run_state = OutputTestRunState::Error(e.clone());
            state.log(format!("Output test stop failed: {e}"));
        }
    }
    Task::none()
}
