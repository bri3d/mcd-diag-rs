//! Adaptations / Coding tab — one shared list/detail view + read/write path
//! for both record catalogs (selected by `RecordKind`). Both are read via
//! UDS 0x22 and written via UDS 0x2E, preceded by the fingerprint writes.

use iced::widget::{button, column, row, rule, scrollable, text, Column};
use iced::{Element, Length, Task};

use mcd_db::codec::decode_structure_into;
use mcd_db::encode::{encode_option_record, prefill_inputs};

use crate::fingerprint::{fingerprint_summary, fingerprint_writes};
use crate::message::{Message, RecordReadOutcome};
use crate::state::{RecordKind, State, Status, WriteConfirm};
use crate::widgets::{
    decoded_table, filter_bar, list_detail_tab, list_pane, record_hint, security_login_row,
    strip_html, value_input_rows, workshop_code_row, ListEntry,
};
use mcd_db::encode::hex_bytes;

// ─── View ───────────────────────────────────────────────────────────────────

pub fn view(state: &State, kind: RecordKind) -> Element<'_, Message> {
    let (label, dir) = match kind {
        RecordKind::Adapt => ("Adaptations", "Adapts"),
        RecordKind::Coding => ("Coding", "Coding"),
    };
    let Some(records) = state.records(kind) else {
        return text(format!(
            "(no {label} records loaded for this variant — \
             check MCD_Data_Output/{dir}/...)"
        ))
        .into();
    };
    if records.is_empty() {
        return text(format!("({label} catalog is empty for this variant)")).into();
    }

    let busy = state.status.is_busy();
    let catalog = kind.catalog();
    let tab = state.catalog(catalog);
    let filter_lc = tab.filter.to_lowercase();

    let build_list = move || {
        let entries = records
            .iter()
            .map(|rec| {
                ListEntry {
                    hint: record_hint(rec.did, rec),
                    ..ListEntry::for_record(
                        rec.did,
                        rec.display_name().unwrap_or(""),
                        None,
                        Message::Selected(catalog, rec.did),
                    )
                }
                .selected(tab.selected == Some(rec.did))
                .read(Some(match kind {
                    RecordKind::Adapt => Message::ReadAdapt(rec.did),
                    RecordKind::Coding => Message::ReadCoding(rec.did),
                }))
            })
            .collect();
        list_pane(entries, &filter_lc, busy, "(no records match the filter)")
    };
    let build_detail = move || match tab.selected {
        Some(did) => record_detail_view(state, kind, did),
        None => {
            text("(pick a record to view its definition; click Read to fetch live data)").into()
        }
    };

    list_detail_tab(
        &state.split,
        filter_bar("name or hex DID", catalog, state),
        build_list,
        build_detail,
    )
}

fn record_detail_view(state: &State, kind: RecordKind, did: u32) -> Element<'_, Message> {
    let Some(def) = state.record_def(kind, did) else {
        return text(format!("0x{did:04X} not in catalog")).into();
    };
    let tab = state.catalog(kind.catalog());
    let (decode_raw, decode) = (tab.decode_raw.as_ref(), &tab.decode);

    let mut col = Column::new().spacing(3);
    col = col.push(
        text(format!(
            "0x{:04X} — {}",
            def.did,
            def.display_name().unwrap_or("")
        ))
        .size(16),
    );
    if let Some(desc) = def.description.as_deref().filter(|s| !s.is_empty()) {
        col = col.push(text(strip_html(desc)).size(12));
    }
    col = col.push(rule::horizontal(1));
    if let Some(raw) = decode_raw {
        col = col.push(text(format!("Raw ({} bytes): {}", raw.len(), hex_bytes(raw))).size(12));
    }
    col = col.push(rule::horizontal(1));
    if decode.is_empty() {
        col = col.push(text("(no live read yet — click Read)").size(12));
    } else {
        col = col.push(decoded_table(decode, 12.0));
    }

    // Write section — only meaningful once read, since the inputs are
    // pre-filled from the live values.
    if decode_raw.is_some() {
        col = col.push(rule::horizontal(1));
        col = col.push(text("Edit values:").size(13));
        let rows = value_input_rows(&def.structure, &tab.inputs, move |idx, value| {
            Message::InputChanged(kind.catalog(), idx, value)
        });
        if rows.is_empty() {
            col = col.push(text("(no editable parameters in this record)").size(12));
        }
        for w in rows {
            col = col.push(w);
        }
        col = col.push(workshop_code_row(state));
        col = col.push(security_login_row(state));
        col = col.push(write_controls(state, kind, did));
    }
    scrollable(col)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// The "Write…" button, or — when a write for this exact record is staged —
/// the byte preview plus Confirm / Cancel buttons.
fn write_controls(state: &State, kind: RecordKind, did: u32) -> Element<'static, Message> {
    let busy = state.status.is_busy();
    match state.write_confirm.as_ref() {
        Some(c) if c.kind == kind && c.did == did => {
            let login_note = match c.login {
                Some(code) => format!("log in (code {code}), "),
                None => String::new(),
            };
            let summary = if c.fingerprint.is_empty() {
                format!(
                    "Will {login_note}write 0x{did:04X} = {}",
                    hex_bytes(&c.bytes)
                )
            } else {
                format!(
                    "Will {login_note}write {}, then 0x{did:04X} = {}",
                    fingerprint_summary(&c.fingerprint),
                    hex_bytes(&c.bytes),
                )
            };
            let confirm = button(text("Confirm write").size(13))
                .on_press_maybe((!busy).then_some(Message::ConfirmWriteRecord));
            let cancel = button(text("Cancel").size(13)).on_press(Message::CancelWriteRecord);
            column![text(summary).size(12), row![confirm, cancel].spacing(6)]
                .spacing(4)
                .into()
        }
        _ => button(text("Write…").size(13))
            .on_press_maybe((!busy).then_some(Message::WriteRecord(kind)))
            .into(),
    }
}

// ─── Ops: read (UDS 0x22) ───────────────────────────────────────────────────

pub fn read_adapt(state: &mut State, did: u32) -> Task<Message> {
    read_record(state, did, true)
}

pub fn read_coding(state: &mut State, did: u32) -> Task<Message> {
    read_record(state, did, false)
}

fn read_record(state: &mut State, did: u32, is_adapt: bool) -> Task<Message> {
    let Some(handle) = state.session_handle.clone() else {
        state.log("Read record: not connected");
        return Task::none();
    };
    state.status = if is_adapt {
        Status::READING_ADAPT
    } else {
        Status::READING_CODING
    };
    state.log(format!(
        "Reading {} DID 0x{did:04X}…",
        if is_adapt { "adaptation" } else { "coding" }
    ));
    Task::future(async move {
        let outcome = handle
            .read_did(did as u16)
            .await
            .map(|raw| RecordReadOutcome { did, raw });
        if is_adapt {
            Message::AdaptReadResult(outcome)
        } else {
            Message::CodingReadResult(outcome)
        }
    })
}

pub fn handle_record_read(
    state: &mut State,
    kind: RecordKind,
    result: Result<RecordReadOutcome, String>,
) -> Task<Message> {
    state.status = Status::Connected;
    let label = kind.label();
    match result {
        Ok(o) => {
            state.log(format!("{label} 0x{:04X}: {} bytes", o.did, o.raw.len()));
            // Cloned so the catalog borrow ends before the tab is written.
            let def = state.record_def(kind, o.did).map(|d| d.structure.clone());
            let tab = state.catalog_mut(kind.catalog());
            tab.select(o.did);
            tab.decode_raw = Some(o.raw.clone());
            if let Some(structure) = def {
                tab.decode = decode_structure_into(&structure, &o.raw);
                // Seed the edit fields so edits happen in place.
                tab.inputs = prefill_inputs(&structure, &o.raw);
            }
        }
        Err(e) => state.log(format!("{label} read failed: {e}")),
    }
    Task::none()
}

// ─── Ops: write (UDS 0x2E) ──────────────────────────────────────────────────

/// Encode the selected record from the user's edits and stage it for the
/// explicit confirmation step. No bus traffic happens here.
pub fn prepare_write(state: &mut State, kind: RecordKind) -> Task<Message> {
    let Some(did) = state.catalog(kind.catalog()).selected else {
        return Task::none();
    };
    let Some(def) = state.record_def(kind, did).cloned() else {
        return Task::none();
    };
    let inputs = &state.catalog(kind.catalog()).inputs;
    let bytes = match encode_option_record(&def.structure, inputs) {
        Ok(Some(b)) => b,
        Ok(None) => {
            state.log(format!(
                "{} 0x{did:04X}: structure is empty, nothing to write",
                kind.label(),
            ));
            return Task::none();
        }
        Err(e) => {
            state.status = Status::Error(e.clone());
            state.log(format!("Write {} 0x{did:04X} blocked: {e}", kind.label()));
            return Task::none();
        }
    };
    // Both writes are preceded by the programmingDate + repair-shop code —
    // many ECUs reject the change otherwise.
    let fingerprint = match fingerprint_writes(&state.workshop_code) {
        Ok(fp) => fp,
        Err(e) => {
            state.status = Status::Error(e.clone());
            state.log(format!("Write {} 0x{did:04X} blocked: {e}", kind.label()));
            return Task::none();
        }
    };
    // Re-apply the SecurityAccess login (if any) in the write's own session.
    let login = state.login.code();
    state.log(format!(
        "{} 0x{did:04X} staged: {} — confirm to write",
        kind.label(),
        hex_bytes(&bytes),
    ));
    state.write_confirm = Some(WriteConfirm {
        kind,
        did,
        bytes,
        fingerprint,
        login,
    });
    Task::none()
}

/// Send the staged write (set up by [`prepare_write`]) to the ECU.
pub fn write_record(state: &mut State) -> Task<Message> {
    let Some(confirm) = state.write_confirm.take() else {
        return Task::none();
    };
    let Some(handle) = state.session_handle.clone() else {
        state.status = Status::Error("not connected".into());
        state.log("Write blocked: not connected");
        return Task::none();
    };
    let WriteConfirm {
        kind,
        did,
        bytes,
        fingerprint,
        login,
    } = confirm;
    let login_note = match login {
        Some(code) => format!("security login (code {code}), "),
        None => String::new(),
    };
    if fingerprint.is_empty() {
        state.log(format!(
            "Writing {login_note}{} 0x{did:04X} = {}",
            kind.label(),
            hex_bytes(&bytes),
        ));
    } else {
        state.log(format!(
            "Writing {login_note}fingerprint [{}], then {} 0x{did:04X} = {}",
            fingerprint_summary(&fingerprint),
            kind.label(),
            hex_bytes(&bytes),
        ));
    }
    state.status = Status::WRITING_RECORD;
    Task::future(async move {
        let result = handle
            .write_record(login, fingerprint, did as u16, bytes)
            .await;
        Message::WriteRecordResult { kind, did, result }
    })
}

pub fn handle_write_result(
    state: &mut State,
    kind: RecordKind,
    did: u32,
    result: Result<(), String>,
) -> Task<Message> {
    match result {
        Ok(()) => {
            state.log(format!(
                "{} 0x{did:04X} written — re-reading to confirm",
                kind.label()
            ));
            // Re-read so the detail pane reflects what actually stuck.
            match kind {
                RecordKind::Adapt => read_record(state, did, true),
                RecordKind::Coding => read_record(state, did, false),
            }
        }
        Err(e) => {
            state.status = Status::Connected;
            state.log(format!("Write {} 0x{did:04X} failed: {e}", kind.label()));
            Task::none()
        }
    }
}
