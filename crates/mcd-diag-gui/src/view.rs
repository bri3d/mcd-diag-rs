//! GUI shell — the window frame, setup panel, and tab bar. Each tab's body is
//! built by its module in `tabs`.

use iced::widget::{
    button, checkbox, column, combo_box, container, pick_list, row, rule, scrollable, space, text,
    text_input,
};
use iced::{Alignment, Element, Length, Padding};

use crate::message::Message;
use crate::state::{InterfaceKind, RecordKind, State, Status, Tab};

pub fn view(state: &State) -> Element<'_, Message> {
    let header = setup_panel(state);
    let body: Element<'_, Message> = if state.session.mwb.is_some() {
        tabs(state)
    } else {
        text("Connect to an ECU to start.").into()
    };
    // The status line goes solid red (themed `danger`) on the last error, so
    // a failure is obvious without reading the log.
    let status_text = text(state.status.label()).size(14);
    let status_elem: Element<'_, Message> = if matches!(state.status, Status::Error(_)) {
        container(status_text)
            .style(container::danger)
            .padding(Padding::from([2, 8]))
            .into()
    } else {
        status_text.into()
    };
    let mut status_bar = row![
        status_elem,
        space::horizontal(),
        checkbox(state.show_log)
            .label("Log")
            .size(15)
            .text_size(12)
            .on_toggle(Message::ShowLogToggled),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    // The trace switch and the clear button only act on the pane, so they show
    // with it.
    if state.show_log {
        status_bar = status_bar
            .push(
                checkbox(crate::trace::enabled())
                    .label("Protocol log")
                    .size(15)
                    .text_size(12)
                    .on_toggle(Message::TraceToggled),
            )
            .push(button("Clear log").on_press(Message::ClearLog));
    }

    // The body is the one element that gives: it takes what is left after the
    // status bar and the log pane, so the log is on screen at any window size.
    let mut shell = column![
        header,
        rule::horizontal(1),
        container(body).height(Length::Fill),
        rule::horizontal(1),
        status_bar,
    ]
    .spacing(10)
    .padding(10);

    if state.show_log {
        // Anchored to the bottom so the newest line stays visible; scroll up for
        // history (`State::push_log` caps the buffer). Monospaced for the hex.
        shell = shell.push(
            scrollable(
                column(
                    state
                        .log
                        .iter()
                        .map(|l| text(l).size(12).font(iced::Font::MONOSPACE).into())
                        .collect::<Vec<_>>(),
                )
                .spacing(2),
            )
            .anchor_bottom()
            .auto_scroll(true)
            .height(Length::Fixed(120.0)),
        );
    }

    container(shell).height(Length::Fill).into()
}

// ─── Setup panel ────────────────────────────────────────────────────────────

fn setup_panel(state: &State) -> Element<'_, Message> {
    let platforms_pick: Element<'_, Message> = pick_list(
        state.platforms.clone(),
        state.selected_platform.clone(),
        Message::PlatformChosen,
    )
    .placeholder("(no platform)")
    .width(Length::Fixed(150.0))
    .into();

    // Searchable combo box — BV lists run long, type-to-filter beats scrolling.
    let bv_pick: Element<'_, Message> = combo_box(
        &state.bv_combo,
        "(pick or search a base variant)",
        state.selected_bv.as_ref(),
        Message::BvChosen,
    )
    .width(Length::Fixed(360.0))
    .into();

    let pick_row = row![
        text("Platform:").width(Length::Fixed(110.0)),
        platforms_pick,
        text("Base variant:").width(Length::Fixed(110.0)),
        bv_pick,
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let iface_pick: Element<'_, Message> = pick_list(
        InterfaceKind::ALL,
        Some(state.interface_kind),
        Message::InterfaceKindChanged,
    )
    .width(Length::Fixed(260.0))
    .into();

    let mut iface_row = row![text("Interface:").width(Length::Fixed(110.0)), iface_pick].spacing(8);
    match state.interface_kind {
        InterfaceKind::J2534 | InterfaceKind::J2534IsoTp => {
            iface_row = iface_row.push(text("DLL:"));
            iface_row = iface_row.push(
                text_input("auto-discover from registry", &state.j2534_dll_path)
                    .on_input(Message::J2534DllChanged)
                    .width(Length::Fixed(300.0)),
            );
        }
        InterfaceKind::DoIp => {
            iface_row = iface_row.push(text("Host:"));
            iface_row = iface_row.push(
                text_input("169.254.x.x[:port]", &state.doip.host)
                    .on_input(Message::DoIpHostChanged)
                    .width(Length::Fixed(200.0)),
            );
            let scan = button(if state.doip.scanning {
                "Scanning…"
            } else {
                "Scan"
            })
            .on_press_maybe((!state.doip.scanning).then_some(Message::DiscoverDoIp));
            iface_row = iface_row.push(scan);
            if !state.doip.entities.is_empty() {
                let selected = state
                    .doip
                    .entities
                    .iter()
                    .find(|e| e.host == state.doip.host.trim())
                    .cloned();
                iface_row = iface_row.push(
                    pick_list(
                        state.doip.entities.as_slice(),
                        selected,
                        Message::DoIpEntityChosen,
                    )
                    .width(Length::Fixed(320.0)),
                );
            }
        }
        InterfaceKind::Fake => {
            iface_row = iface_row.push(text("Fixture:"));
            iface_row = iface_row.push(
                text_input("path to .can fixture", &state.fake_path)
                    .on_input(Message::FakePathChanged)
                    .width(Length::Fixed(300.0)),
            );
            iface_row = iface_row.push(button("Browse…").on_press(Message::BrowseFakePath));
        }
        InterfaceKind::Panda => {}
    }

    let connect_btn =
        button("Connect").on_press_maybe(state.can_connect().then_some(Message::Connect));
    let mut action_row = row![connect_btn].spacing(8).align_y(Alignment::Center);
    // Fixed at open on a hardware ISO 15765 channel, so it is a connect-time
    // setting rather than a per-command one.
    if state.interface_kind.is_can() {
        action_row = action_row.push(text("STmin (µs):"));
        action_row = action_row.push(
            text_input("ECU default", &state.stmin_input)
                .on_input(Message::StminChanged)
                .width(Length::Fixed(90.0)),
        );
        action_row = action_row.push(
            text("Gap between transmitted consecutive frames; takes effect on connect.").size(12),
        );
    }

    // When a `MCD_Data_Output.zip` was auto-detected next to the exe the
    // MCD-root browse row is unnecessary — replace it with a "Data:" label.
    let source_row: Element<'_, Message> = if state.data_from_zip() {
        row![
            text("Data:").width(Length::Fixed(110.0)),
            text(state.data_label()).size(13),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    } else {
        row![
            text("MCD root:").width(Length::Fixed(110.0)),
            text_input("path to MCD_Data_Output", &state.mcd_root_input)
                .on_input(Message::McdRootChanged)
                .width(Length::Fixed(500.0)),
            button("Browse…").on_press(Message::BrowseMcdRoot),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    };

    column![source_row, pick_row, iface_row, action_row]
        .spacing(6)
        .into()
}

// ─── Tab bar ────────────────────────────────────────────────────────────────

fn tabs(state: &State) -> Element<'_, Message> {
    // A tab the connected module has nothing for is left out entirely — the
    // Installation List is gateway-only.
    let tab_buttons =
        Tab::ALL
            .iter()
            .filter(|t| state.tab_available(**t))
            .fold(row![].spacing(4), |r, &t| {
                let mut btn = button(text(t.label()));
                if state.tab != t {
                    btn = btn.on_press(Message::TabChanged(t));
                }
                r.push(btn)
            });
    let body: Element<'_, Message> = match state.tab {
        Tab::Identification => crate::tabs::identification::view(state),
        Tab::Dids => crate::tabs::dids::view(state),
        Tab::Dtcs => crate::tabs::dtcs::view(state),
        Tab::Adaptations => crate::tabs::records::view(state, RecordKind::Adapt),
        Tab::Coding => crate::tabs::records::view(state, RecordKind::Coding),
        Tab::BasicSettings => crate::tabs::basic_settings::view(state),
        Tab::OutputTests => crate::tabs::output_tests::view(state),
        Tab::InstallationList => crate::tabs::installation::view(state),
        Tab::Flash => crate::tabs::flash::view(state),
    };
    column![tab_buttons, body]
        .spacing(8)
        .height(Length::Fill)
        .into()
}
