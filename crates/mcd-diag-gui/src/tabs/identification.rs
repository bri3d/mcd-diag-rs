//! Identification tab — the key/value table read at connect time.

use iced::widget::{column, rule, scrollable, text};
use iced::{Element, Length};

use crate::message::Message;
use crate::state::State;

pub fn view(state: &State) -> Element<'_, Message> {
    use iced::widget::table::{self, table};

    let ev = state
        .session
        .detected_ev
        .as_deref()
        .unwrap_or("<not detected>");
    let header = text(format!("Detected ECU variant: {ev}")).size(16);

    // `table`, not `grid` — rows are content-sized, not square.
    let body: Element<'_, Message> = if state.session.identification.is_empty() {
        text("(no identification data yet)").into()
    } else {
        table(
            [
                table::column(text("Parameter").size(13), |(k, _): (&String, &String)| {
                    text(k).size(13)
                })
                .width(Length::Fixed(320.0)),
                table::column(text("Value").size(13), |(_, v): (&String, &String)| {
                    text(v).size(13)
                })
                .width(Length::Fill),
            ],
            state.session.identification.iter(),
        )
        .padding_x(6)
        .padding_y(2)
        .into()
    };

    scrollable(column![header, rule::horizontal(1), body].spacing(2))
        .height(Length::FillPortion(1))
        .into()
}
