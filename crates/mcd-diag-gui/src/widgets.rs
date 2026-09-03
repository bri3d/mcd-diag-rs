//! Shared view scaffolding.
//!
//! The DIDs, Adaptations, Coding, Basic Settings and Output Tests tabs share
//! one shape: a filter box above a draggable list-on-left / detail-on-right
//! `pane_grid`. `filter_bar` + `list_pane` + `list_detail_tab` are that shape;
//! each tab supplies only its own list entries and detail builder. The rest
//! here (`value_input_rows`, `decoded_table`, …) are widgets reused verbatim
//! across several tabs.

use std::collections::BTreeMap;

use iced::widget::{
    button, column, container, pane_grid, pick_list, row, rule, scrollable, text, text_input,
    tooltip, Column,
};
use iced::{Alignment, Element, Length};

use mcd_db::codec::{DecodedRow, DecodedValue};
use mcd_db::encode::{self, ValueInput};
use mcd_db::model::{DidDef, Structure};

use crate::message::Message;
use crate::state::{Catalog, PaneRole, SplitPanes, State};

/// One entry in a filtered list pane (the left side of a list/detail tab).
pub struct ListEntry {
    /// Lowercased text the filter substring-matches against.
    pub haystack: String,
    /// Row-button label (may be truncated by the pane width).
    pub label: String,
    /// Optional dimmer second line under `label` — e.g. the long name when
    /// `label` carries the short name. `None` (or empty) renders one line.
    pub sublabel: Option<String>,
    /// Full, untruncated tooltip shown on hover.
    pub hint: String,
    /// Draw the highlight box — this is the selected entry.
    pub selected: bool,
    /// Sent when the row button is clicked.
    pub select: Message,
    /// Inline "Read" button: `Some` adds it (disabled while busy), `None`
    /// omits it (Basic Settings / Output Tests have no per-row read).
    pub read: Option<Message>,
}

impl ListEntry {
    /// The row every catalog tab builds: a `0xNNNN  name` label over the
    /// long name, both searchable, with the full pair as the tooltip.
    /// `read` and `selected` are the caller's to set.
    pub fn for_record(id: u32, name: &str, long_name: Option<&str>, select: Message) -> ListEntry {
        let long = long_name.unwrap_or("");
        ListEntry {
            haystack: format!("{long} {name} 0x{id:04X}").to_lowercase(),
            label: format!("0x{id:04X}  {name}"),
            // Only when it says something the label does not.
            sublabel: (!long.is_empty() && long != name).then(|| long.to_string()),
            hint: format!(
                "0x{id:04X}  {name}
{long}"
            ),
            selected: false,
            select,
            read: None,
        }
    }

    pub fn selected(mut self, yes: bool) -> ListEntry {
        self.selected = yes;
        self
    }

    pub fn hint(mut self, hint: String) -> ListEntry {
        self.hint = hint;
        self
    }

    pub fn read(mut self, msg: Option<Message>) -> ListEntry {
        self.read = msg;
        self
    }
}

/// The filter text box shared by the top of every list/detail tab.
pub fn filter_bar<'a>(
    placeholder: &'static str,
    which: Catalog,
    state: &'a State,
) -> Element<'a, Message> {
    let value = &state.catalog(which).filter;
    row![
        text("Filter:").width(Length::Fixed(60.0)),
        text_input(placeholder, value)
            .on_input(move |v| Message::FilterChanged(which, v))
            .width(Length::Fixed(400.0)),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .into()
}

/// Build the scrollable, filtered list for the left pane of a list/detail tab.
/// Row buttons flex to the pane width so the draggable divider stays useful at
/// any size; `empty` shows when nothing matches the current filter.
pub fn list_pane<'a>(
    entries: Vec<ListEntry>,
    filter_lc: &str,
    busy: bool,
    empty: &str,
) -> Element<'a, Message> {
    let mut col = Column::new().spacing(2);
    let mut shown = 0usize;
    for e in entries {
        if !filter_lc.is_empty() && !e.haystack.contains(filter_lc) {
            continue;
        }
        shown += 1;
        // Two-line row when a sublabel is supplied: the short name on top, the
        // long name dimmer beneath (Basic Settings / Output Tests carry both).
        let label_body: Element<'a, Message> = match e.sublabel {
            Some(sub) if !sub.is_empty() => column![
                text(e.label).size(13).wrapping(text::Wrapping::WordOrGlyph),
                text(sub).size(11).wrapping(text::Wrapping::WordOrGlyph),
            ]
            .spacing(0)
            .into(),
            _ => text(e.label)
                .size(13)
                .wrapping(text::Wrapping::WordOrGlyph)
                .into(),
        };
        let row_btn = button(label_body).width(Length::Fill).on_press(e.select);
        let mut r = row![hover_hint(row_btn, e.hint)]
            .spacing(6)
            .align_y(Alignment::Center);
        if let Some(msg) = e.read {
            r = r.push(button(text("Read").size(13)).on_press_maybe((!busy).then_some(msg)));
        }
        col = if e.selected {
            col.push(container(r).style(container::rounded_box))
        } else {
            col.push(r)
        };
    }
    if shown == 0 {
        col = col.push(text(empty.to_string()).size(12));
    }
    fill_scroll(col)
}

/// Filter row + draggable list/detail `pane_grid`. The `build_*` closures are
/// re-invoked by the pane_grid layout closure (once per pane), so the list and
/// detail are rebuilt against the current `State`.
pub fn list_detail_tab<'a>(
    split: &'a SplitPanes,
    filter: Element<'a, Message>,
    build_list: impl Fn() -> Element<'a, Message> + 'a,
    build_detail: impl Fn() -> Element<'a, Message> + 'a,
) -> Element<'a, Message> {
    let grid = pane_grid::PaneGrid::new(&split.0, move |_pane, role, _maximized| {
        let body = match role {
            PaneRole::List => build_list(),
            PaneRole::Detail => build_detail(),
        };
        pane_grid::Content::new(body)
    })
    .on_resize(8, Message::PaneResized)
    .spacing(8)
    .height(Length::Fill);

    column![filter, grid].spacing(6).height(Length::Fill).into()
}

/// A detail pane's heading: `0xNNNN — name`, an optional second line
/// (description or long name, HTML stripped), then a rule.
pub fn detail_header<'a>(id: u32, name: &str, subtitle: Option<&str>) -> Element<'a, Message> {
    let mut col = Column::new()
        .spacing(3)
        .push(text(format!("0x{id:04X} — {name}")).size(16));
    if let Some(sub) = subtitle.filter(|s| !s.is_empty()) {
        col = col.push(text(strip_html(sub)).size(12));
    }
    col.push(rule::horizontal(1)).into()
}

/// The raw bytes of the last read (when any) over the decoded rows, or the
/// "click Read" placeholder.
pub fn raw_and_decoded<'a>(raw: Option<&[u8]>, rows: &'a [DecodedRow]) -> Element<'a, Message> {
    let mut col = Column::new().spacing(3);
    if let Some(raw) = raw {
        col = col.push(
            text(format!(
                "Raw ({} bytes): {}",
                raw.len(),
                encode::hex_bytes(raw)
            ))
            .size(12),
        );
    }
    col = col.push(rule::horizontal(1));
    if rows.is_empty() {
        col.push(text("(no live read yet — click Read)").size(12))
    } else {
        col.push(decoded_table(rows, 12.0))
    }
    .into()
}

/// A tab root: the column, scrollable, filling the pane both ways.
pub fn fill_scroll<'a>(col: Column<'a, Message>) -> Element<'a, Message> {
    scrollable(col)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// Encode a request's option record from the current inputs for preview.
/// `render` gets the bytes (`None` when the record is empty or absent) and
/// produces the hint; an unfilled input yields `(false, reason)`.
pub fn option_preview(
    structure: Option<&Structure>,
    inputs: &BTreeMap<usize, String>,
    render: impl Fn(Option<&[u8]>) -> String,
) -> (bool, String) {
    let Some(structure) = structure else {
        return (true, render(None));
    };
    match encode::encode_option_record(structure, inputs) {
        Ok(bytes) => (true, render(bytes.as_deref().filter(|b| !b.is_empty()))),
        Err(e) => (false, format!("needs user input: {e}")),
    }
}

/// Build one input-widget row per editable parameter of `structure`. Shared by
/// the Adapt/Coding, Basic Settings and Output Tests detail panes; `on_change`
/// maps `(parameter index, new text)` to the right message.
pub fn value_input_rows(
    structure: &Structure,
    inputs: &BTreeMap<usize, String>,
    on_change: impl Fn(usize, String) -> Message + Copy + 'static,
) -> Vec<Element<'static, Message>> {
    let mut rows = Vec::new();
    for (idx, p) in structure.parameters.iter().enumerate() {
        let Some(kind) = encode::value_input_for(p) else {
            continue;
        };
        let label = p.display_name().unwrap_or("value").to_string();
        let current = inputs.get(&idx).cloned().unwrap_or_default();
        let widget: Element<'static, Message> = match kind {
            ValueInput::Choice(options) => {
                pick_list(options, inputs.get(&idx).cloned(), move |v| {
                    on_change(idx, v)
                })
                .placeholder("(choose a value)")
                .text_size(13)
                .width(Length::Fixed(280.0))
                .into()
            }
            ValueInput::Number { unit } => {
                let field = text_input("number", &current)
                    .on_input(move |v| on_change(idx, v))
                    .size(13)
                    .width(Length::Fixed(180.0));
                match unit {
                    Some(u) => row![field, text(u).size(12)]
                        .spacing(6)
                        .align_y(Alignment::Center)
                        .into(),
                    None => field.into(),
                }
            }
            ValueInput::Hex => text_input("hex bytes, e.g. 01 A0", &current)
                .on_input(move |v| on_change(idx, v))
                .size(13)
                .width(Length::Fixed(280.0))
                .into(),
        };
        rows.push(
            row![
                // MCD parameter long-names are long, unbroken identifiers —
                // wrap at the glyph level so they stay in the label column.
                text(format!("{label}:"))
                    .width(Length::Fixed(220.0))
                    .size(12)
                    .wrapping(text::Wrapping::WordOrGlyph),
                widget,
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into(),
        );
    }
    rows
}

/// The workshop / repair-shop code (DID 0xF198) input row, shared by the
/// Adapt/Coding write panes and the Basic-Settings routine pane. Clearing the
/// field skips the fingerprint write.
pub fn workshop_code_row(state: &State) -> Element<'_, Message> {
    row![
        text("Workshop code 0xF198:")
            .width(Length::Fixed(220.0))
            .size(12),
        text_input(
            "hex, e.g. 42 04 20 42 B1 3D — blank to skip",
            &state.workshop_code,
        )
        .on_input(Message::WorkshopCodeChanged)
        .size(13)
        .width(Length::Fixed(320.0)),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .into()
}

/// The SecurityAccess "login" row — a numeric code field plus a "Log in"
/// button and a status label — shared by the Adapt/Coding write panes and
/// the Basic-Settings routine pane. A successful login is remembered and
/// re-applied in-session before each protected write; editing the code
/// clears it.
pub fn security_login_row(state: &State) -> Element<'_, Message> {
    let can_login = !state.status.is_busy() && !state.login_code.trim().is_empty();
    row![
        text("Security login:").width(Length::Fixed(220.0)).size(12),
        text_input("numeric code, e.g. 20103", &state.login_code)
            .on_input(Message::LoginCodeChanged)
            .size(13)
            .width(Length::Fixed(180.0)),
        button(text("Log in").size(13)).on_press_maybe(can_login.then_some(Message::SecurityLogin)),
        text(state.login.label()).size(12),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .into()
}

/// Wrap `content` so hovering it pops up `hint` after a short delay — list-row
/// labels are width-truncated, this surfaces the full name without selecting.
pub fn hover_hint<'a>(
    content: impl Into<Element<'a, Message>>,
    hint: String,
) -> Element<'a, Message> {
    tooltip(
        content,
        container(text(hint).size(12))
            .padding(8)
            .max_width(440.0)
            .style(container::rounded_box),
        tooltip::Position::FollowCursor,
    )
    .delay(std::time::Duration::from_millis(350))
    .into()
}

/// Full, untruncated label plus description for a DID / record row tooltip.
pub fn record_hint(did: u32, def: &DidDef) -> String {
    let mut hint = format!("0x{did:04X}  {}", def.display_name().unwrap_or(""));
    if let Some(desc) = def.description.as_deref().filter(|s| !s.is_empty()) {
        hint.push_str("\n\n");
        hint.push_str(strip_html(desc).trim());
    }
    hint
}

/// Render a decoded record as an aligned field / value / unit table (the
/// field name is indented by nesting depth). `size` is the text size in px.
pub fn decoded_table<'a>(rows: &'a [DecodedRow], size: f32) -> Element<'a, Message> {
    use iced::widget::table::{self, table};

    table(
        [
            table::column(text("Field").size(size), move |r: &DecodedRow| {
                let indent = "  ".repeat(r.depth as usize);
                text(format!("{indent}{}", r.name))
                    .size(size)
                    .wrapping(text::Wrapping::WordOrGlyph)
            })
            .width(Length::Fixed(300.0)),
            table::column(text("Value").size(size), move |r: &DecodedRow| {
                let v = match &r.value {
                    DecodedValue::Float(f) => format!("{f:.6}"),
                    other => other.display(),
                };
                text(v).size(size)
            })
            .width(Length::Fixed(150.0)),
            table::column(text("Unit").size(size), move |r: &DecodedRow| {
                text(r.unit.as_deref().unwrap_or("").to_string()).size(size)
            })
            .width(Length::Fill),
        ],
        rows.iter(),
    )
    .padding_x(6)
    .padding_y(2)
    .into()
}

/// Strip HTML tags from an MCD description string.
pub fn strip_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}
