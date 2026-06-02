//! DTCs tab — read / clear stored fault codes and their freeze-frame
//! snapshots. DTC and freeze-frame wire layouts: see `mcd-db` FORMATS.md.

use std::sync::Arc;

use iced::widget::{button, column, container, pick_list, row, rule, scrollable, space, text, Column};
use iced::{Alignment, Element, Length, Padding};

use mcd_db::codec::decode_structure_into;
use mcd_db::freezeframe::FreezeFrameCatalog;
use mcd_db::index::BaseVariantIndex;
use mcd_db::model::Dtc;

use crate::message::{Message, RawDtcEntry};
use crate::state::{DtcFilter, FreezeFrameRecordRows, FreezeFrameSnapshot, State, Status};
use crate::util::hex_bytes;
use crate::widgets::decoded_table;
use iced::Task;

// ─── View ───────────────────────────────────────────────────────────────────

pub fn view(state: &State) -> Element<'_, Message> {
    let read_btn = button("Read DTCs").on_press_maybe(
        matches!(state.status, Status::Connected | Status::Idle).then_some(Message::ReadDtcs),
    );
    let clear_btn = button("Clear DTCs").on_press_maybe(
        matches!(state.status, Status::Connected | Status::Idle).then_some(Message::ClearDtcs),
    );
    let filter_pick: Element<'_, Message> =
        pick_list(DtcFilter::ALL, Some(state.dtc_filter), Message::DtcFilterChanged)
            .width(Length::Fixed(160.0))
            .into();

    let mut col = Column::new().spacing(2);
    let mut count_label = String::new();
    match state.session.dtcs.as_ref() {
        None => col = col.push(text("(no DTCs read yet — click Read DTCs)")),
        Some(list) if list.is_empty() => col = col.push(text("✓ no DTCs stored")),
        Some(list) => {
            let busy = state.status.is_busy();
            let shown: Vec<_> = list
                .iter()
                .filter(|d| state.dtc_filter.matches(d.level as u8))
                .collect();
            count_label = format!("{} of {} shown", shown.len(), list.len());
            if shown.is_empty() {
                col = col.push(text("(no DTCs match the current filter)"));
            }
            for d in shown {
                let desc = d
                    .raw_description
                    .as_deref()
                    .unwrap_or("(no description in DB)");
                let ff_btn = button(text("Read snapshot").size(11)).on_press_maybe(
                    (!busy).then_some(Message::FetchFreezeFrame(d.trouble_code)),
                );
                col = col.push(
                    row![
                        dtc_severity_chip(d.level as u8),
                        column![
                            text(format!(
                                "{}  [{}]  status=0x{:02X}",
                                d.dtc,
                                dtc_status_label(d.level as u8),
                                d.level
                            ))
                            .size(13),
                            text(desc).size(11),
                        ]
                        .spacing(0)
                        .width(Length::Fill),
                        ff_btn,
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
                if let Some(snapshot) = state.freeze_frames_for_dtc.get(&d.trouble_code) {
                    col = col.push(freeze_frame_block(snapshot));
                }
                col = col.push(rule::horizontal(1));
            }
        }
    }
    let controls = row![read_btn, clear_btn, filter_pick, text(count_label).size(12)]
        .spacing(8)
        .align_y(Alignment::Center);
    column![controls, scrollable(col).height(Length::Fixed(420.0))].spacing(6).into()
}

/// Decode an ISO 14229-1 DTC status byte into a short, human label. Bit names
/// match the standard; the "Active" filter is `failed | confirmed`.
fn dtc_status_label(status: u8) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if status & 0x01 != 0 { parts.push("failed"); }
    if status & 0x04 != 0 { parts.push("pending"); }
    if status & 0x08 != 0 { parts.push("confirmed"); }
    if status & 0x80 != 0 { parts.push("MIL"); }
    if parts.is_empty() { "—".into() } else { parts.join(", ") }
}

/// A small coloured severity chip for a DTC row: `danger` red for a stored /
/// failing fault, `warning` amber for one only requesting the MIL.
fn dtc_severity_chip(status: u8) -> Element<'static, Message> {
    let chip = |label, style: fn(&iced::Theme) -> container::Style| {
        container(text(label).size(10))
            .style(style)
            .padding(Padding::from([1, 5]))
            .into()
    };
    if DtcFilter::Active.matches(status) {
        chip("ACTIVE", container::danger)
    } else if DtcFilter::Mil.matches(status) {
        chip("MIL", container::warning)
    } else {
        space().into()
    }
}

fn freeze_frame_block(snapshot: &FreezeFrameSnapshot) -> Element<'_, Message> {
    let mut col = Column::new().spacing(1).padding(Padding::from([2, 14]));
    if let Some(err) = snapshot.error.as_deref() {
        col = col.push(text(format!("error: {err}")).size(11));
    }
    if !snapshot.raw.is_empty() {
        col = col.push(
            text(format!(
                "  raw ({} bytes): {}",
                snapshot.raw.len(),
                hex_bytes(&snapshot.raw)
            ))
            .size(10),
        );
    }
    if snapshot.records.is_empty() && snapshot.error.is_none() {
        col = col.push(text("(no snapshot records returned)").size(11));
    }
    for record in &snapshot.records {
        col = col.push(
            text(format!("  [record 0x{:02X}] {}", record.record_id, record.name)).size(12),
        );
        if record.rows.is_empty() {
            col = col.push(text("    (no decoded rows — schema mismatch?)").size(11));
        } else {
            col = col.push(decoded_table(&record.rows, 11.0));
        }
    }
    col.into()
}

// ─── Ops ────────────────────────────────────────────────────────────────────

pub fn read_dtcs(state: &mut State) -> Task<Message> {
    let Some(handle) = state.session_handle.clone() else {
        state.log("Read DTCs: not connected");
        return Task::none();
    };
    state.status = Status::ReadingDtcs;
    state.log("Reading DTCs via UDS 0x19 0x02 0xFF…");
    Task::future(async move { Message::DtcReadResult(handle.read_dtcs().await) })
}

pub fn clear_dtcs(state: &mut State) -> Task<Message> {
    let Some(handle) = state.session_handle.clone() else {
        state.log("Clear DTCs: not connected");
        return Task::none();
    };
    state.status = Status::ClearingDtcs;
    state.log("Clearing DTCs via UDS 0x14 FF FF FF…");
    Task::future(async move { Message::ClearDtcsResult(handle.clear_dtcs().await) })
}

pub fn handle_dtc_clear(state: &mut State, result: Result<(), String>) -> Task<Message> {
    match result {
        Ok(()) => {
            state.log("DTCs cleared — re-reading to confirm…");
            // Drop the stale list + freeze frames, then re-read.
            state.session.dtcs = None;
            state.freeze_frames_for_dtc.clear();
            read_dtcs(state)
        }
        Err(e) => {
            state.status = Status::Connected;
            state.log(format!("Clear DTCs failed: {e}"));
            Task::none()
        }
    }
}

pub fn handle_dtc_read(state: &mut State, result: Result<Vec<RawDtcEntry>, String>) -> Task<Message> {
    state.status = Status::Connected;
    let raw = match result {
        Ok(raw) => raw,
        Err(e) => {
            state.log(format!("DTC read failed: {e}"));
            return Task::none();
        }
    };
    state.log(format!("Read {} DTC entries", raw.len()));

    // Load the description database for the detected variant. On any failure
    // we keep the DTCs — just without descriptions — and log the reason.
    let detected_ev = state.session.detected_ev.clone();
    let dtcs = match state.current_bv().cloned() {
        None => {
            state.log("DTC descriptions unavailable: no base variant selected");
            Vec::new()
        }
        Some(bv) => match load_dtc_database(&bv, detected_ev.as_deref()) {
            Ok(d) => {
                state.log(format!(
                    "DTC database loaded: {} entries (EV={})",
                    d.len(),
                    detected_ev.as_deref().unwrap_or("<none>"),
                ));
                d
            }
            Err(e) => {
                state.log(format!("DTC descriptions unavailable: {e}"));
                Vec::new()
            }
        },
    };

    // Sample line so a wire-vs-DB key mismatch shows in the log.
    if let (Some(w), Some(d)) = (raw.first(), dtcs.first()) {
        state.log(format!(
            "DTC sample — wire=0x{:06X}, db.trouble_code=0x{:06X} (dtc={})",
            w.dtc_24, d.trouble_code, d.dtc,
        ));
    }

    let merged = annotate_dtcs(raw, &dtcs);
    let matched = merged.iter().filter(|d| d.raw_description.is_some()).count();
    state.log(format!(
        "{}/{} DTCs matched a database description",
        matched,
        merged.len(),
    ));
    state.session.dtcs = Some(Arc::new(merged));
    Task::none()
}

fn load_dtc_database(
    bv: &BaseVariantIndex,
    detected_ev: Option<&str>,
) -> Result<Vec<Dtc>, String> {
    let ev = detected_ev.ok_or("ECU variant not detected")?;
    match bv.load_ev_dtcs(ev) {
        Some(Ok(dtcs)) => Ok(dtcs),
        Some(Err(e)) => Err(format!("failed to parse DTC file: {e}")),
        None => Err(format!(
            "no DTCDOP_VAGUDS_*.c matching '{ev}' for BV '{}'",
            bv.name
        )),
    }
}

/// Annotate `raw` entries with descriptions from the database. VW UDS ECUs
/// report DTCs as a proprietary 3-byte fault number — the database's
/// `trouble_code` field — so that is the primary lookup key; the SAE J2012
/// form is a fallback. The displayed code always comes from the database.
fn annotate_dtcs(raw: Vec<RawDtcEntry>, db: &[Dtc]) -> Vec<Dtc> {
    let mut out = Vec::with_capacity(raw.len());
    for entry in raw {
        let hit = db
            .iter()
            .find(|d| d.trouble_code == entry.dtc_24)
            .or_else(|| {
                let sae = format_dtc(entry.dtc_24);
                db.iter().find(|d| d.dtc == sae)
            });
        out.push(match hit {
            Some(d) => Dtc {
                trouble_code: entry.dtc_24,
                dtc: d.dtc.clone(),
                level: entry.status as u32,
                raw_description: d.raw_description.clone(),
                translated_description: d.translated_description.clone(),
            },
            None => Dtc {
                trouble_code: entry.dtc_24,
                dtc: format!("0x{:06X}", entry.dtc_24),
                level: entry.status as u32,
                raw_description: None,
                translated_description: None,
            },
        });
    }
    out
}

/// 24-bit UDS DTC → SAE J2012 string (`"P012300"`). Encoding: FORMATS.md §7.
fn format_dtc(code: u32) -> String {
    let letter = match (code >> 22) & 0b11 {
        0 => 'P',
        1 => 'C',
        2 => 'B',
        _ => 'U',
    };
    let remaining = code & 0x3FFFFF;
    format!("{letter}{remaining:06X}")
}

// ─── Freeze frames (UDS 0x19 0x06) ──────────────────────────────────────────

pub fn fetch_freeze_frame(state: &mut State, dtc_24: u32) -> Task<Message> {
    let Some(handle) = state.session_handle.clone() else {
        state.log("Freeze frame: not connected");
        return Task::none();
    };
    state.status = Status::ReadingFreezeFrame;
    state.freeze_frame_fetch = Some(dtc_24);
    state.log(format!("Reading freeze frame for DTC 0x{dtc_24:06X}…"));
    Task::future(async move {
        let result = handle.read_freeze_frame(dtc_24).await;
        Message::FreezeFrameResult { dtc_24, result }
    })
}

pub fn handle_freeze_frame(
    state: &mut State,
    dtc_24: u32,
    result: Result<Vec<u8>, String>,
) -> Task<Message> {
    state.status = Status::Connected;
    state.freeze_frame_fetch = None;
    match result {
        Ok(payload) => {
            state.log(format!(
                "DTC 0x{dtc_24:06X} freeze frame: {} bytes",
                payload.len()
            ));
            let snapshot =
                decode_freeze_frame_payload(state.session.freeze_frames.as_deref(), &payload);
            state.freeze_frames_for_dtc.insert(dtc_24, snapshot);
        }
        Err(e) => {
            state.log(format!("Freeze frame read failed: {e}"));
            state.freeze_frames_for_dtc.insert(
                dtc_24,
                FreezeFrameSnapshot {
                    raw: Vec::new(),
                    records: Vec::new(),
                    error: Some(e),
                },
            );
        }
    }
    Task::none()
}

/// Split a UDS `0x19 0x06` positive-response payload into its extended-data
/// records, sized via the EV's `FF_*.c` catalog. Layout: see FORMATS.md §7.
fn decode_freeze_frame_payload(
    catalog: Option<&FreezeFrameCatalog>,
    payload: &[u8],
) -> FreezeFrameSnapshot {
    let mut snapshot = FreezeFrameSnapshot {
        raw: payload.to_vec(),
        records: Vec::new(),
        error: None,
    };
    if payload.len() < 4 {
        snapshot.error = Some(format!("response too short: {} bytes", payload.len()));
        return snapshot;
    }
    let mut off = 4; // skip 3-byte DTC + 1-byte status
    while off < payload.len() {
        let record_id = payload[off] as u32;
        off += 1;
        let Some(catalog) = catalog else {
            snapshot.records.push(FreezeFrameRecordRows {
                record_id,
                name: format!("record {record_id}"),
                rows: Vec::new(),
            });
            // No catalog — bail out so we don't misframe the rest.
            break;
        };
        let Some(record) = catalog.lookup(record_id) else {
            // Unknown record id — we don't know its length to skip past it.
            snapshot.records.push(FreezeFrameRecordRows {
                record_id,
                name: format!("unknown record 0x{record_id:02X}"),
                rows: Vec::new(),
            });
            break;
        };
        let byte_size = record.structure.byte_size.unwrap_or(0) as usize;
        if byte_size == 0 || off + byte_size > payload.len() {
            // Variable / end-of-PDU record — consume the remainder.
            let rows = decode_structure_into(&record.structure, &payload[off..]);
            snapshot.records.push(FreezeFrameRecordRows {
                record_id,
                name: record.name.clone(),
                rows,
            });
            break;
        }
        let slice = &payload[off..off + byte_size];
        let rows = decode_structure_into(&record.structure, slice);
        snapshot.records.push(FreezeFrameRecordRows {
            record_id,
            name: record.name.clone(),
            rows,
        });
        off += byte_size;
    }
    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dtc_format() {
        // See FORMATS.md §7: byte0[7:6] = letter (P/C/B/U), low 22 bits hex.
        assert_eq!(format_dtc(0x012300), "P012300");
        // byte0 = 0b11_00_0100 = 0xC4 → letter U, remaining 0x041500.
        assert_eq!(format_dtc(0xC41500), "U041500");
        // byte0 = 0b01_01_0000 = 0x50 → letter C, remaining 0x102500.
        assert_eq!(format_dtc(0x502500), "C102500");
        // byte0 = 0b10_00_0011 = 0x83 → letter B, remaining 0x038A12.
        assert_eq!(format_dtc(0x838A12), "B038A12");
    }
}
