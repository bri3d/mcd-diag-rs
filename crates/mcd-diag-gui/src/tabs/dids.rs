//! DIDs (Measured Value Blocks) tab — browse the MWB catalog and read live
//! values via UDS 0x22.

use iced::widget::{text, Column};
use iced::{Element, Task};

use crate::message::{Message, ReadOutcome};
use crate::state::{Catalog, State, Status};
use crate::widgets::{
    detail_header, fill_scroll, filter_bar, list_detail_tab, list_pane, raw_and_decoded,
    record_hint, ListEntry,
};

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
                ListEntry::for_record(
                    id,
                    def.display_name().unwrap_or(""),
                    None,
                    Message::Selected(Catalog::Dids, id),
                )
                .hint(record_hint(id, def))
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
    let col = Column::new()
        .spacing(3)
        .push(detail_header(
            did as u32,
            def.display_name().unwrap_or(""),
            def.description.as_deref(),
        ))
        .push(raw_and_decoded(
            state.dids.raw.as_deref(),
            &state.dids.decoded,
        ));
    fill_scroll(col)
}

// ─── Ops ────────────────────────────────────────────────────────────────────

pub fn read_did(state: &mut State, did: u16) -> Task<Message> {
    let Some(handle) = state.handle_or_log("Read DID") else {
        return Task::none();
    };
    state.status = Status::READING_DID;
    state.log(format!("Reading DID 0x{did:04X}…"));
    Task::future(async move {
        let result = handle.read_did(did).await.map(|raw| ReadOutcome {
            did: did as u32,
            raw,
        });
        Message::DidReadResult(result)
    })
}

pub fn handle_did_read(state: &mut State, result: Result<ReadOutcome, String>) -> Task<Message> {
    match result {
        Ok(outcome) => {
            state.status = Status::Connected;
            state.log(format!(
                "DID 0x{:04X} read: {} bytes",
                outcome.did,
                outcome.raw.len()
            ));
            // Select the DID so the detail-pane header matches the decoded data.
            state.dids.select(outcome.did);
            state.dids.raw = Some(outcome.raw.clone());
            let def = state
                .session
                .mwb
                .as_ref()
                .and_then(|mwb| mwb.dids.get(&(outcome.did as u16)));
            if let Some(def) = def {
                state.dids.decoded = mcd_db::codec::decode_did(def, &outcome.raw);
            }
        }
        Err(e) => {
            state.log(format!("DID read failed: {e}"));
            state.status = Status::Error(e);
        }
    }
    Task::none()
}
