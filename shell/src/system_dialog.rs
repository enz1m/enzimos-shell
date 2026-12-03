//! The shared layout of the desktop's system prompts: administrator
//! authentication, keyring and GnuPG passphrases, network secrets, drive
//! unlock and agent consent.
//!
//! Every prompt is a fixed-width column with even padding: a header (symbol and
//! title), the message, the prompt's own rows, and a right-aligned button row.
//! The compositor fixes a prompt's size when it maps, so each prompt measures
//! this column before it opens and asks for exactly that height. A wrong
//! password or similar state replaces the field's label rather than adding a
//! row, so the window rarely needs to grow; when it would, [`refit`] tells the
//! prompt to reopen at the new height. When the content gets shorter again the
//! prompt shrinks in place with [`shrink`], keeping its top edge.

use enzui_theme::{Palette, WeightRung};
use enzui_widgets::icon::enz_icon;
use enzui_widgets::text::{TextSize, TextTone, enz_text};
use iced::widget::{Space, column, container, row};
use iced::{Alignment, Element, Length, window};
use std::cell::OnceCell;

/// The logical width of every system prompt.
pub const WIDTH: f32 = 440.0;
/// The inset between the window edge and the content, on all four sides.
pub const PADDING: f32 = 20.0;
/// The gap between the message, identity and field sections.
pub const SPACING: f32 = 12.0;
/// The gap above the button row.
const ACTIONS_GAP: f32 = 20.0;
const LABEL_GAP: f32 = 6.0;
const SYMBOL: f32 = 20.0;
const MIN_HEIGHT: f32 = 120.0;
const MAX_HEIGHT: f32 = 640.0;

/// The symbol and title that open every prompt.
pub fn header<'a, M: 'a>(icon: &'static str, title: impl Into<String>) -> Element<'a, M> {
    header_with(enz_icon(icon).size(SYMBOL).into_element(), title, None)
}

/// A header with a caller-supplied symbol (an application icon) and an
/// optional trailing element such as a queue position.
pub fn header_with<'a, M: 'a>(
    symbol: Element<'a, M>,
    title: impl Into<String>,
    trailing: Option<Element<'a, M>>,
) -> Element<'a, M> {
    let mut header = row![
        symbol,
        enz_text(title.into())
            .size(TextSize::Title3)
            .weight_rung(WeightRung::Semibold)
            .width(Length::Fill)
            .into_element(),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    if let Some(trailing) = trailing {
        header = header.push(trailing);
    }
    header.into()
}

/// The prompt's explanation in secondary text.
pub fn message<'a, M: 'a>(text: impl Into<String>, palette: &Palette) -> Element<'a, M> {
    enz_text(text.into())
        .muted_on(palette.surface)
        .width(Length::Fill)
        .into_element()
}

/// What a field's label line shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note<'a> {
    /// The plain label.
    None,
    /// Information that stands in for the label.
    Info(&'a str),
    /// An error that stands in for the label.
    Error(&'a str),
}

/// A field with its label line above. A note takes the label's place, so the
/// row keeps its height when an error appears. Pass the field without a label;
/// its accessible name is set here and includes the note.
pub fn field<'a, M: Clone + 'a>(
    label: &str,
    note: Note<'_>,
    input: enzui_widgets::text_field::EnzTextField<'a, M>,
    palette: &Palette,
) -> Element<'a, M> {
    let line: Element<'a, M> = match note {
        Note::None => enz_text(label.to_owned())
            .size(TextSize::Footnote)
            .weight_rung(WeightRung::Medium)
            .muted_on(palette.surface)
            .into_element(),
        Note::Info(text) => enz_text(text.to_owned())
            .size(TextSize::Footnote)
            .weight_rung(WeightRung::Medium)
            .muted_on(palette.surface)
            .width(Length::Fill)
            .into_element(),
        Note::Error(text) => enz_text(text.to_owned())
            .size(TextSize::Footnote)
            .weight_rung(WeightRung::Medium)
            .tone_on(TextTone::Danger, palette.surface)
            .width(Length::Fill)
            .into_element(),
    };
    let name = match note {
        Note::None => label.to_owned(),
        Note::Info(text) | Note::Error(text) => format!("{label}. {text}"),
    };
    column![line, input.aria_label(name).into_element()]
        .spacing(LABEL_GAP)
        .width(Length::Fill)
        .into()
}

/// The button row: an optional control at the start, then the buttons at the
/// end with the default action last.
pub fn actions<'a, M: 'a>(
    leading: Option<Element<'a, M>>,
    buttons: impl IntoIterator<Item = Element<'a, M>>,
) -> Element<'a, M> {
    let mut actions = row![].spacing(8).align_y(Alignment::Center);
    if let Some(leading) = leading {
        actions = actions.push(leading);
    }
    actions = actions.push(Space::new().width(Length::Fill));
    for button in buttons {
        actions = actions.push(button);
    }
    actions.into()
}

/// The sections stacked above the button row.
pub fn body<'a, M: 'a>(
    sections: impl IntoIterator<Item = Element<'a, M>>,
    actions: Element<'a, M>,
) -> Element<'a, M> {
    column![
        column(sections).spacing(SPACING).width(Length::Fill),
        actions
    ]
    .spacing(ACTIONS_GAP)
    .width(Length::Fill)
    .into()
}

/// The window surface around a [`body`].
pub fn surface<'a, M: 'a>(body: Element<'a, M>, palette: &Palette) -> Element<'a, M> {
    let background = palette.surface;
    container(body)
        .padding(PADDING)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(background.into()),
            ..Default::default()
        })
        .into()
}

/// Window settings for a prompt of the given height.
pub fn window_settings(application_id: &str, height: f32) -> window::Settings {
    window::Settings {
        size: iced::Size::new(WIDTH, height),
        resizable: false,
        decorations: false,
        exit_on_close_request: false,
        platform_specific: window::settings::PlatformSpecific {
            application_id: application_id.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// The window height that fits a [`body`], or `fallback` when no renderer is
/// available to measure it.
pub fn height<M>(body: Element<'_, M>, fallback: f32) -> f32 {
    MEASURER.with(|measurer| {
        measurer
            .get_or_init(Measurer::new)
            .as_ref()
            .map_or(fallback, |measurer| {
                (measurer.height(body, WIDTH - 2.0 * PADDING) + 2.0 * PADDING)
                    .clamp(MIN_HEIGHT, MAX_HEIGHT)
                    .ceil()
            })
    })
}

/// The height `element` takes at `width`, or `None` when no renderer is
/// available to measure it.
pub fn measure<M>(element: Element<'_, M>, width: f32) -> Option<f32> {
    MEASURER.with(|measurer| {
        measurer
            .get_or_init(Measurer::new)
            .as_ref()
            .map(|measurer| measurer.height(element, width))
    })
}

/// Whether a [`body`] fits a window opened at `height`.
pub fn fits<M>(body: Element<'_, M>, height: f32) -> bool {
    self::height(body, height) <= height
}

/// How a mapped prompt follows a change in its content height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Refit {
    /// The window already has the content's height.
    Keep,
    /// The content got shorter: shrink the mapped window in place.
    Shrink(f32),
    /// The content got taller: reopen at this height, which restarts the arming delay.
    Reopen(f32),
}

/// What a prompt opened at `current` does when its content needs `needed`.
pub fn refit(needed: f32, current: f32) -> Refit {
    if needed > current {
        Refit::Reopen(needed)
    } else if needed + 0.5 < current {
        Refit::Shrink(needed)
    } else {
        Refit::Keep
    }
}

/// Shrinks this process's mapped prompt to `height` through the compositor,
/// which keeps the window's top edge, so the content does not move. Without a
/// compositor connection the prompt keeps its size.
pub fn shrink<M: Send + 'static>(application_id: &'static str, height: f32) -> iced::Task<M> {
    iced::Task::future(async move {
        if let Ok(compositor) = crate::compositor::Compositor::from_environment() {
            compositor.shrink_prompt(application_id, height).await;
        }
    })
    .discard()
}

thread_local! {
    static MEASURER: OnceCell<Option<Measurer>> = const { OnceCell::new() };
}

/// Lays content out with a headless renderer, before any window exists.
struct Measurer(iced::Renderer);

impl Measurer {
    fn new() -> Option<Self> {
        use iced::advanced::renderer::{Headless, Settings};
        iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            Settings::default(),
            Some("tiny-skia"),
        ))
        .map(Self)
    }

    fn height<M>(&self, mut element: Element<'_, M>, width: f32) -> f32 {
        use iced::advanced::layout::{Limits, Measure};
        use iced::advanced::widget::Tree;
        // A new tree has no children until it is reconciled with the widget.
        let mut tree = Tree::new(element.as_widget());
        tree.diff(element.as_widget_mut());
        let limits = Limits::new(iced::Size::ZERO, iced::Size::new(width, f32::INFINITY));
        element
            .as_widget_mut()
            .measure(&mut tree, &self.0, &limits)
            .size()
            .height
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use enzui_widgets::button::enz_button;
    use enzui_widgets::text_field::enz_text_field;

    fn prompt(note: Note<'_>, message: &str) -> Element<'static, ()> {
        let palette = Palette::dark();
        body(
            [
                header::<()>("lock-keyhole", "Authentication required"),
                self::message(message.to_owned(), &palette),
                field(
                    "Password",
                    note,
                    enz_text_field("", "", "", |_| ()).secure(true),
                    &palette,
                ),
            ],
            actions(
                None,
                [
                    enz_button("Cancel", ()).into_element(),
                    enz_button("Authenticate", ()).into_element(),
                ],
            ),
        )
    }

    #[test]
    fn a_prompt_opens_at_its_content_height() {
        let short = height(prompt(Note::None, "Needed to install updates."), 0.0);
        let long = height(
            prompt(
                Note::None,
                &"An application wants to change a system setting. ".repeat(4),
            ),
            0.0,
        );
        assert!(short > 2.0 * PADDING + 100.0 && short < 260.0, "{short}");
        assert!(long > short + 30.0, "{short} {long}");
    }

    #[test]
    fn a_wrong_password_keeps_the_prompt_height() {
        let message = "Needed to install updates.";
        let plain = height(prompt(Note::None, message), 0.0);
        let error = prompt(
            Note::Error("That password is not correct. Try again."),
            message,
        );
        assert!(fits(error, plain));
    }

    #[test]
    fn a_prompt_shrinks_back_after_a_long_notice() {
        let message = "Needed to install updates.";
        let plain = height(prompt(Note::None, message), 0.0);
        let long = "Authentication failed because the account is locked after too many attempts. "
            .repeat(2);
        let tall = height(prompt(Note::Error(&long), message), 0.0);
        assert_eq!(refit(tall, plain), Refit::Reopen(tall));
        let short = height(prompt(Note::Error("Try again."), message), tall);
        assert_eq!(refit(short, tall), Refit::Shrink(plain));
        assert_eq!(refit(plain, plain), Refit::Keep);
    }
}
