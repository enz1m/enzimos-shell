use crate::Message;
use enzimos_shell::presentation::FitHeight;
use enzui_widgets::motion::SlideDirection;
use iced::{
    Element, Length,
    widget::{container, mouse_area},
};

#[allow(
    clippy::too_many_arguments,
    reason = "The region combines caller-owned presentation and input state."
)]
pub(crate) fn view<'a>(
    content: Element<'a, Message>,
    visible: bool,
    direction: SlideDirection,
    hidden: Message,
    theme: &iced::Theme,
    reveal: enzimos_shell::reveal::Reveal,
    input: Option<enzimos_shell::surface_input::SurfaceInput>,
    expressive: Option<enzui_theme::ExpressiveMotion>,
) -> Element<'a, Message> {
    view_fitted(
        content, visible, direction, hidden, theme, reveal, input, None, None, expressive, None,
    )
}

#[allow(
    clippy::too_many_arguments,
    reason = "The view composes independent state and actions supplied by its caller."
)]
pub(crate) fn view_fitted<'a>(
    content: Element<'a, Message>,
    visible: bool,
    direction: SlideDirection,
    hidden: Message,
    theme: &iced::Theme,
    reveal: enzimos_shell::reveal::Reveal,
    input: Option<enzimos_shell::surface_input::SurfaceInput>,
    fit: Option<FitHeight>,
    glass: Option<enzui_theme::MaterialStyle>,
    expressive: Option<enzui_theme::ExpressiveMotion>,
    outside: Option<Message>,
) -> Element<'a, Message> {
    let fit = fit.or_else(|| {
        matches!(&hidden, Message::ControlsHidden(_)).then(|| {
            let inset = enzimos_shell::panel_style::INSET * 2.0 + reveal.join();
            FitHeight {
                targets: vec![
                    (
                        "control-grid-extent".into(),
                        inset + enzimos_shell::control_layout::ACTIONS_ROW,
                    ),
                    ("control-body-extent".into(), inset),
                ],
                minimum: 180.0,
            }
        })
    });
    let margins = reveal.margins();
    mouse_area(
        container(enzimos_shell::presentation::attached_fitted(
            container(mouse_area(content).on_press(Message::RegionInterior))
                .padding(margins)
                .into(),
            visible,
            direction,
            theme,
            Some(hidden),
            reveal,
            fit,
            input,
            glass,
            expressive,
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .clip(true),
    )
    .on_press(outside.unwrap_or(if reveal.is_island() {
        Message::RegionInterior
    } else {
        Message::DismissRegions
    }))
    .into()
}

pub(crate) struct Popup {
    pub visible: bool,
    pub bottom: bool,
    pub hidden: Message,
    pub theme: iced::Theme,
    pub attachment: enzimos_shell::reveal::Attachment,
    pub radius: f32,
    pub color: iced::Color,
    pub expressive: Option<enzui_theme::ExpressiveMotion>,
    pub input: Option<enzimos_shell::surface_input::SurfaceInput>,
    /// The panel's shadow and the room its window keeps for one.
    pub shadow: enzimos_shell::reveal::PanelShadow,
    /// Liquid glass for a floating panel's body, when the compositor paints it.
    pub glass: Option<enzui_theme::MaterialStyle>,
}

pub(crate) fn popup(content: Element<'_, Message>, popup: Popup) -> Element<'_, Message> {
    popup_fitted(content, popup, None, None)
}

/// With `outside` the whole window takes the pointer, and a press beside the
/// panel sends that message.
pub(crate) fn popup_fitted<'a>(
    content: Element<'a, Message>,
    popup: Popup,
    fit: Option<FitHeight>,
    outside: Option<Message>,
) -> Element<'a, Message> {
    popup_with_input(
        content,
        popup,
        fit,
        (false, outside.is_some()),
        None,
        outside,
    )
}

/// A popup in a window with room to spare; `column` lets it join the frame's
/// far edge. Without `shape_input` the whole window takes the pointer.
pub(crate) fn popup_in_slot(
    content: Element<'_, Message>,
    popup: Popup,
    column: Option<enzimos_shell::reveal::Column>,
    shape_input: bool,
) -> Element<'_, Message> {
    popup_with_input(
        content,
        popup,
        None,
        (shape_input, !shape_input),
        column,
        None,
    )
}

fn popup_with_input<'a>(
    content: Element<'a, Message>,
    popup: Popup,
    fit: Option<FitHeight>,
    (shape_input, open_input): (bool, bool),
    column: Option<enzimos_shell::reveal::Column>,
    outside: Option<Message>,
) -> Element<'a, Message> {
    let mut reveal = enzimos_shell::reveal::Reveal::popup(
        popup.bottom,
        popup.attachment,
        popup.radius,
        popup.color,
        popup.shadow,
    );
    reveal.shape_input = shape_input;
    reveal.open_input = open_input;
    reveal.column = column;
    view_fitted(
        content,
        popup.visible,
        if popup.bottom {
            SlideDirection::Down
        } else {
            SlideDirection::Up
        },
        popup.hidden,
        &popup.theme,
        reveal,
        popup.input,
        fit,
        popup.glass,
        popup.expressive,
        outside,
    )
}
