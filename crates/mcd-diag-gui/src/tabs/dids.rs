//! DIDs (Measured Value Blocks) tab — browse the MWB catalog and read live
//! values via UDS 0x22.

use iced::widget::{rule, scrollable, text, Column};
use iced::{Element, Length, Task};

use crate::message::{DidReadOutcome, Message};
use crate::state::{Catalog, State, Status};
use crate::widgets::{
    decoded_table, filter_bar, list_detail_tab, list_pane, record_hint, strip_html, ListEntry,
};
use mcd_db::encode::hex_bytes;

// ─── View ───────────────────────────────────────────────────────────────────

pub fn view(state: &State) -> Element<'_, Message> {
    let Some(mwb) = state.session.mwb.as_ref() else {
        return text("(no DID database loaded)").into();
    };
    let busy = state.status.is_busy();
    let tab = state.catalog(Catalog::Dids);
    let filter_lc = tab.filter.to_lowercase();

    let build_list = move || {
        let entries = mwb
            .dids
            .iter()
            .map(|(did, def)| {
                let id = *did as u32;
                ListEntry {
                    hint: record_hint(id, def),
                    ..ListEntry::for_record(
                        id,
                        def.display_name().unwrap_or(""),
                        None,
                        Message::Selected(Catalog::Dids, id),
                    )
                }
                .selected(tab.selected == Some(id))
                .read(Some(Message::ReadDid(*did)))
            })
            .collect();
        list_pane(entries, &filter_lc, busy, "(no DIDs match the filter)")
    };
    let build_detail = move || match tab.selected {
        Some(did) => did_detail_view(state, did as u16),
        None => text("(pick a DID to view its definition; click Read to fetch live data)").into(),
    };

    list_detail_tab(
        &state.split,
        filter_bar("name or 4-digit hex", Catalog::Dids, state),
        build_list,
        build_detail,
    )
}

fn did_detail_view(state: &State, did: u16) -> Element<'_, Message> {
    let Some(mwb) = state.session.mwb.as_ref() else {
        return text("no DB").into();
    };
    let Some(def) = mwb.dids.get(&did) else {
        return text(format!("DID 0x{did:04X} not in current database")).into();
    };
    let mut col = Column::new().spacing(3);
    col = col.push(
        text(format!(
            "0x{did:04X} — {}",
            def.display_name().unwrap_or("")
        ))
        .size(16),
    );
    if let Some(desc) = def.description.as_deref() {
        if !desc.is_empty() {
            col = col.push(text(strip_html(desc)).size(12));
        }
    }
    col = col.push(rule::horizontal(1));
    if let Some(raw) = state.dids.decode_raw.as_ref() {
        col = col.push(text(format!("Raw ({} bytes): {}", raw.len(), hex_bytes(raw))).size(12));
    }
    col = col.push(rule::horizontal(1));
    if state.dids.decode.is_empty() {
        col = col.push(text("(no live read yet — click Read)").size(12));
    } else {
        col = col.push(decoded_table(&state.dids.decode, 12.0));
    }
    scrollable(col)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

// ─── Ops ────────────────────────────────────────────────────────────────────

pub fn read_did(state: &mut State, did: u16) -> Task<Message> {
    let Some(handle) = state.session_handle.clone() else {
        state.log("Read DID: not connected");
        return Task::none();
    };
    state.status = Status::READING_DID;
    state.log(format!("Reading DID 0x{did:04X}…"));
    Task::future(async move {
        let result = handle
            .read_did(did)
            .await
            .map(|raw| DidReadOutcome { did, raw });
        Message::DidReadResult(result)
    })
}

pub fn handle_did_read(state: &mut State, result: Result<DidReadOutcome, String>) -> Task<Message> {
    state.status = Status::Connected;
    match result {
        Ok(outcome) => {
            state.log(format!(
                "DID 0x{:04X} read: {} bytes",
                outcome.did,
                outcome.raw.len()
            ));
            // Select the DID so the detail-pane header matches the decoded data.
            state.dids.select(outcome.did as u32);
            state.dids.decode_raw = Some(outcome.raw.clone());
            if let Some(mwb) = state.session.mwb.as_ref() {
                if let Some(def) = mwb.dids.get(&outcome.did) {
                    state.dids.decode = mcd_db::codec::decode_did(def, &outcome.raw);
                }
            }
            Task::none()
        }
        Err(e) => {
            state.log(format!("DID read failed: {e}"));
            Task::none()
        }
    }
}
