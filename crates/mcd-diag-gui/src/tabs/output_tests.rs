//! Output Tests tab — browse and run the ECU's `0x2F` actuator tests.

use iced::widget::{button, row, rule, text, Column};
use iced::{Element, Task};

use mcd_db::encode::{encode_option_record, hex_bytes};

use crate::message::Message;
use crate::security::login_note;
use crate::state::{Catalog, OutputTestRunState, State, Status};
use crate::widgets::{
    detail_header, fill_scroll, filter_bar, list_detail_tab, list_pane, option_preview,
    security_login_row, value_input_rows, ListEntry,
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

    let tab = state.catalog(Catalog::OutputTests);
    let filter_lc = tab.filter.to_lowercase();

    let build_list = move || {
        let entries = ot
            .tests
            .iter()
            .map(|t| {
                ListEntry::for_record(
                    t.did,
                    &t.name,
                    t.long_name.as_deref(),
                    Message::Selected(Catalog::OutputTests, t.did),
                )
                .selected(tab.selected == Some(t.did))
            })
            .collect();
        list_pane(
            entries,
            &filter_lc,
            false,
            "(no output tests extracted for this variant)",
        )
    };
    let build_detail = move || match tab.selected {
        Some(did) => output_test_detail_view(state, did),
        None => text("(pick an output test to inspect or run)").into(),
    };

    list_detail_tab(
        &state.split,
        filter_bar("name or DID hex", Catalog::OutputTests, state),
        build_list,
        build_detail,
    )
}

fn output_test_detail_view(state: &State, did: u32) -> Element<'_, Message> {
    let Some(test) = state.selected_test_def() else {
        return text(format!("0x{did:04X} not in current catalog")).into();
    };
    let mut col = Column::new().spacing(3).push(detail_header(
        test.did,
        &test.name,
        test.long_name.as_deref(),
    ));

    // One input widget per editable IO-control-data parameter.
    if let Some(cd) = test.control_data.as_ref() {
        for w in value_input_rows(cd, &state.output_tests.inputs, |idx, value| {
            Message::InputChanged(Catalog::OutputTests, idx, value)
        }) {
            col = col.push(w);
        }
    }

    // Request-frame preview: `2F <DID> 03 <control_state>`.
    let head = format!("request: 2F {}", hex_bytes(&(did as u16).to_be_bytes()));
    let (eligible, hint) = option_preview(
        test.control_data.as_ref(),
        &state.output_tests.inputs,
        |bytes| match bytes {
            Some(b) => format!("{head} 03 {}", hex_bytes(b)),
            None => format!("{head} 03  (no control data)"),
        },
    );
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

    if let Some(raw) = state.output_tests.raw.as_ref() {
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
    fill_scroll(col)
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
        Some(s) => match encode_option_record(s, &state.output_tests.inputs) {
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
    let Some(handle) = state.handle_or_log("Run output test") else {
        state.ot_run_state = OutputTestRunState::Error("not connected".into());
        return Task::none();
    };
    // Re-apply the SecurityAccess login (if any) in the test's session.
    let login = state.login.code();
    state.ot_run_state = OutputTestRunState::Starting;
    state.output_tests.raw = None;
    let state_hex = if control_state.is_empty() {
        "(no control data)".to_string()
    } else {
        hex_bytes(&control_state)
    };
    state.log(format!(
        "Output test 0x{did:04X} RUN — {}2F {} {control_parameter:02X} {state_hex}",
        login_note(login),
        hex_bytes(&(did as u16).to_be_bytes()),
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
    let Some(handle) = state.handle_or_log("Stop output test") else {
        state.ot_run_state = OutputTestRunState::Error("not connected".into());
        return Task::none();
    };
    state.ot_run_state = OutputTestRunState::Stopping;
    state.log(format!(
        "Output test 0x{did:04X} STOP — 2F {} 00",
        hex_bytes(&(did as u16).to_be_bytes()),
    ));
    Task::future(async move {
        let result = handle.io_control(None, did as u16, 0x00, Vec::new()).await;
        Message::OutputTestStopResult(result)
    })
}

pub fn handle_output_test_run(state: &mut State, result: Result<Vec<u8>, String>) -> Task<Message> {
    match result {
        Ok(echo) => {
            state.status = Status::Connected;
            state.ot_run_state = OutputTestRunState::Running;
            state.log(format!(
                "Output test running — ECU echo: {}",
                if echo.is_empty() {
                    "(none)".into()
                } else {
                    hex_bytes(&echo)
                },
            ));
            state.output_tests.raw = Some(echo);
        }
        Err(e) => {
            state.log(format!("Output test run failed: {e}"));
            test_failed(state, e);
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
            state.status = Status::Connected;
            state.ot_run_state = OutputTestRunState::Stopped;
            state.output_tests.raw = Some(echo);
            state.log("Output test stopped — control returned to ECU");
        }
        Err(e) => {
            state.log(format!("Output test stop failed: {e}"));
            test_failed(state, e);
        }
    }
    Task::none()
}

/// A 0x2F request failed on the wire: shown on the tab and in the status bar.
fn test_failed(state: &mut State, e: String) {
    state.ot_run_state = OutputTestRunState::Error(e.clone());
    state.status = Status::Error(e);
}
