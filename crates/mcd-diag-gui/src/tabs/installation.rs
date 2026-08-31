//! Installation List tab — the gateway's view of the whole car.
//!
//! One `0x22` batch read of the gateway's node tables, joined into one row per
//! module: *coded / present / faults / bus*. That is a whole-vehicle scan with
//! no probing of 70 CAN ids, and it is how ODIS builds its control-module
//! list. Rows resolve to a base variant through the node's `SFT…` text id, so
//! a row can be clicked to connect straight to the module it names.
//!
//! Only shown for a gateway — `State::tab_available` hides it everywhere else.
//! See `mcd_db::installation` and `docs/gateway-installation-list.md`.

use std::collections::BTreeMap;

use iced::widget::{button, checkbox, column, row, rule, scrollable, space, text, Column};
use iced::{Alignment, Element, Length, Task};

use mcd_db::installation::{self, InstallationRow, LIST_DIDS};

use crate::message::Message;
use crate::state::{State, Status};
use crate::widgets::{filter_bar, hover_hint};

/// Columns of the joined table, left to right. `PRESENT` and `SPECIFIED` lead
/// because their disagreement is the diagnosis.
const COLUMNS: [(u16, &str, f32); 4] = [
    (installation::SPECIFIED, "Coded", 150.0),
    (installation::PRESENT, "Present", 150.0),
    (installation::FAULTS, "Faults", 150.0),
    (installation::BUS, "Bus", 170.0),
];

// ─── View ───────────────────────────────────────────────────────────────────

pub fn view(state: &State) -> Element<'_, Message> {
    let Some(catalog) = state.session.installation.as_ref() else {
        return text("(this module publishes no installation list)").into();
    };
    let busy = state.status.is_busy();

    let read_btn = button(text("Read installation list").size(13))
        .on_press_maybe((!busy).then_some(Message::ReadInstallationList));

    let mut controls = row![
        read_btn,
        checkbox(state.install_show_all)
            .label("Show all known nodes")
            .on_toggle(Message::InstallShowAllToggled)
            .size(15)
            .text_size(13),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    if !state.install_rows.is_empty() {
        let installed = state
            .install_rows
            .iter()
            .filter(|r| r.is_installed())
            .count();
        let faults = state
            .install_rows
            .iter()
            .filter(|r| r.flag(installation::FAULTS) == Some(true))
            .count();
        let mismatched = state
            .install_rows
            .iter()
            .filter(|r| r.mismatch().is_some())
            .count();
        controls = controls.push(space::horizontal());
        controls = controls.push(
            text(format!(
                "{installed} installed · {faults} with faults · {mismatched} mismatched"
            ))
            .size(12),
        );
    }

    let body: Element<'_, Message> = if state.install_rows.is_empty() {
        text(format!(
            "(no read yet — the database describes {} nodes across {} table(s); click Read)",
            catalog.nodes.len(),
            catalog.columns.len(),
        ))
        .size(12)
        .into()
    } else {
        table_view(state)
    };

    column![
        controls,
        filter_bar(
            "node number, module name or base variant",
            &state.install_filter,
            Message::InstallFilterChanged,
        ),
        rule::horizontal(1),
        body,
    ]
    .spacing(8)
    .into()
}

/// The joined table. Deliberately a plain scrollable column of rows rather
/// than the shared list/detail split: every cell is one short phrase, so the
/// whole car fits on screen and there is no detail worth a second pane.
fn table_view(state: &State) -> Element<'_, Message> {
    let filter = state.install_filter.to_lowercase();
    let busy = state.status.is_busy();

    let mut col = Column::new().spacing(2).push(header_row());
    let mut shown = 0usize;
    for r in &state.install_rows {
        if !state.install_show_all && !r.is_installed() {
            continue;
        }
        if !filter.is_empty() && !haystack(r).contains(&filter) {
            continue;
        }
        shown += 1;
        col = col.push(node_row(state, r, busy));
    }
    if shown == 0 {
        col = col.push(
            text(if state.install_show_all {
                "(no node matches the filter)"
            } else {
                "(no node is installed — tick \"Show all known nodes\" to see the rest)"
            })
            .size(12),
        );
    }
    scrollable(col)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn header_row<'a>() -> Element<'a, Message> {
    let mut r = row![
        text("Node").size(12).width(Length::Fixed(50.0)),
        text("Module").size(12).width(Length::Fixed(240.0)),
    ]
    .spacing(6);
    for (_, label, width) in COLUMNS {
        r = r.push(text(label).size(12).width(Length::Fixed(width)));
    }
    r = r.push(text("Base variant").size(12).width(Length::Fill));
    column![r, rule::horizontal(1)].spacing(2).into()
}

fn node_row<'a>(state: &'a State, r: &'a InstallationRow, busy: bool) -> Element<'a, Message> {
    let name = r.name.clone().unwrap_or_else(|| "—".to_string());
    let mut out = row![
        text(format!("0x{:02X}", r.node))
            .size(12)
            .width(Length::Fixed(50.0)),
        text(name)
            .size(12)
            .width(Length::Fixed(240.0))
            .wrapping(text::Wrapping::WordOrGlyph),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    for (did, _, width) in COLUMNS {
        let cell = r
            .label(did)
            .map(str::to_string)
            .unwrap_or_else(|| "—".to_string());
        out = out.push(text(cell).size(12).width(Length::Fixed(width)));
    }

    // The base-variant cell doubles as the "connect to this module" action.
    // Only offer it for a module actually present on the bus and known to the
    // current platform's index — connecting to a coded-but-missing module
    // would just time out.
    let bv_cell: Element<'a, Message> = match r.base_variant.as_deref() {
        Some(bv) => {
            let selectable = !busy
                && r.flag(installation::PRESENT) != Some(false)
                && state
                    .index
                    .as_ref()
                    .zip(state.selected_platform.as_deref())
                    .and_then(|(idx, plat)| idx.base_variant(plat, bv))
                    .is_some();
            let label = text(bv).size(12).wrapping(text::Wrapping::WordOrGlyph);
            if selectable {
                hover_hint(
                    button(label)
                        .on_press(Message::ConnectToBaseVariant(bv.to_string()))
                        .width(Length::Fill),
                    connect_hint(r, bv),
                )
            } else {
                label.width(Length::Fill).into()
            }
        }
        None => text("—").size(12).width(Length::Fill).into(),
    };
    out = out.push(bv_cell);

    match r.mismatch() {
        // A mismatch is the whole point of the view, so it is spelled out on
        // the row rather than left to be inferred from two columns.
        Some(note) => row![out, text(note).size(11)].spacing(8).into(),
        None => out.into(),
    }
}

fn connect_hint(r: &InstallationRow, bv: &str) -> String {
    let mut hint = format!("Connect to {bv}");
    if let Some(addr) = r.addresses {
        hint.push_str(&format!("\ntx 0x{:03X} / rx 0x{:03X}", addr.tx, addr.rx));
    }
    hint
}

fn haystack(r: &InstallationRow) -> String {
    format!(
        "{:02x} {} {}",
        r.node,
        r.name.as_deref().unwrap_or(""),
        r.base_variant.as_deref().unwrap_or(""),
    )
    .to_lowercase()
}

// ─── Ops ────────────────────────────────────────────────────────────────────

pub fn read_list(state: &mut State) -> Task<Message> {
    let Some(handle) = state.session_handle.clone() else {
        state.log("Installation list: not connected");
        return Task::none();
    };
    // Ask only for the tables this ECU's database actually describes — a
    // variant that omits one would answer NRC 0x31 for it.
    let dids: Vec<u16> = match state.session.installation.as_ref() {
        Some(c) => c.columns.iter().map(|c| c.did).collect(),
        None => LIST_DIDS.to_vec(),
    };
    state.status = Status::ReadingInstallationList;
    state.log(format!(
        "Reading installation list ({} tables)…",
        dids.len()
    ));
    Task::future(async move { Message::InstallationListResult(handle.read_dids(dids).await) })
}

pub fn handle_read(
    state: &mut State,
    result: Result<BTreeMap<u16, Vec<u8>>, String>,
) -> Task<Message> {
    state.status = Status::Connected;
    match result {
        Ok(raw) => {
            state.log(format!(
                "Installation list: {} of {} table(s) answered",
                raw.len(),
                state
                    .session
                    .installation
                    .as_ref()
                    .map(|c| c.columns.len())
                    .unwrap_or(0),
            ));
            state.install_raw = raw;
            state.rebuild_install_rows();
            let installed = state
                .install_rows
                .iter()
                .filter(|r| r.is_installed())
                .count();
            let unresolved = state
                .install_rows
                .iter()
                .filter(|r| r.is_installed() && r.base_variant.is_none())
                .count();
            state.log(format!(
                "{installed} module(s) installed; {unresolved} did not resolve to a base variant"
            ));
            Task::none()
        }
        Err(e) => {
            state.log(format!("Installation list read failed: {e}"));
            state.status = Status::Error(e);
            Task::none()
        }
    }
}
