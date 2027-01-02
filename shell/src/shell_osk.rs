use super::{Message, Shell, window_settings};
use enzimos_shell::compositor::ControlGeometry;
use enzimos_shell::i18n::tr;
use enzimos_shell::osk_hold::{HeldKeys, Hold};
use enzimos_shell::osk_letters::{OskLetters, held_letters, shifted};
use enzimos_shell::shortcut_map::KeyLabels;
use enzimos_shell::virtual_keyboard::Named;
use enzui_widgets::text::enz_text;
use iced::widget::{column, container, row};
use iced::{Element, Length, Task, window};

const WIDTH: f32 = 644.0;
const HEIGHT: f32 = 268.0;
const KEY: f32 = 52.0;
const GAP: f32 = 6.0;
const WIDE_KEY: f32 = 72.0;
const BOTTOM_KEYS: [f32; 7] = [WIDE_KEY, KEY, 232.0, KEY, KEY, WIDE_KEY, KEY];
// Room the glass leaves around the keys.
const INSET: f32 = 16.0;
const SYMBOLS: [&str; 4] = ["!@#$%^&*()", "-_=+[]{}\\|", ";:'\",.<>/?", "`~€£¥§°"];

/// The window width that fits a layout's longest row at full key size.
fn width_for(letters: &OskLetters) -> f32 {
    (full_key_width(&letters.rows, false) + INSET).clamp(WIDTH, 2.0 * WIDTH)
}

fn row_width(keys: usize, wide_keys: usize) -> f32 {
    keys as f32 * KEY
        + wide_keys as f32 * WIDE_KEY
        + (keys + wide_keys).saturating_sub(1) as f32 * GAP
}

fn bottom_row_width() -> f32 {
    BOTTOM_KEYS.iter().sum::<f32>() + (BOTTOM_KEYS.len() - 1) as f32 * GAP
}

fn full_key_width(rows: &[Vec<String>; 4], symbols: bool) -> f32 {
    rows.iter()
        .enumerate()
        .map(|(index, row)| {
            let wide_keys = if index == 3 {
                if symbols { 1 } else { 2 }
            } else {
                0
            };
            row_width(row.len(), wide_keys)
        })
        .fold(bottom_row_width(), f32::max)
}

fn key_scale(rows: &[Vec<String>; 4], symbols: bool, width: f32) -> f32 {
    ((width - INSET).max(0.0) / full_key_width(rows, symbols)).min(1.0)
}

// Non-focusing keyboard overlay targeting the previously focused application.
#[derive(Clone, Debug, Default)]
pub(crate) struct Osk {
    window: Option<window::Id>,
    placing: bool,
    shift: bool,
    symbols: bool,
    /// The active layout's letter keys, refreshed when the layout changes.
    letters: OskLetters,
    width: f32,
}

#[derive(Clone, Debug)]
pub(crate) enum OskMessage {
    Placed(Result<ControlGeometry, String>, OskLetters, f32),
    Layout(KeyLabels),
    Text(String),
    Key(Named),
    Shift,
    Symbols,
    Close,
    Sent(Result<(), String>),
}

impl Osk {
    pub(crate) fn owns(&self, id: window::Id) -> bool {
        self.window == Some(id)
    }
    pub(crate) fn shown(&self) -> bool {
        self.window.is_some() || self.placing
    }
}

impl Shell {
    pub(crate) fn toggle_osk(&mut self) -> Task<Message> {
        if self.osk.shown() {
            return self.osk_message(OskMessage::Close);
        }
        self.osk.placing = true;
        let compositor = self.compositor.clone();
        let (metrics, bar) = (self.metrics, self.bar);
        Task::perform(
            async move {
                let letters = OskLetters::from_labels(&KeyLabels::read(&compositor).await);
                let width = width_for(&letters);
                let placed = compositor
                    .prepare_overlay("dev.enzim.Keyboard", width, HEIGHT, false, metrics, bar)
                    .await;
                (placed, letters, width)
            },
            |(placed, letters, width)| Message::Osk(OskMessage::Placed(placed, letters, width)),
        )
    }

    pub(crate) fn osk_message(&mut self, message: OskMessage) -> Task<Message> {
        let compositor = self.compositor.clone();
        // A click on a key (or on the bar) can take focus from the app being
        // typed into, so each key first hands focus back to that app.
        let send = move |work: Box<dyn FnOnce() -> Result<(), String> + Send>| {
            Task::perform(
                async move {
                    compositor.focus_previous().await?;
                    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
                    tokio::task::spawn_blocking(work)
                        .await
                        .unwrap_or_else(|_| Err(tr("shell-typing-stopped").into()))
                },
                |result| Message::Osk(OskMessage::Sent(result)),
            )
        };
        match message {
            OskMessage::Placed(result, letters, width) => {
                if !std::mem::replace(&mut self.osk.placing, false) || self.osk.window.is_some() {
                    return Task::none();
                }
                let width = match result {
                    Ok(geometry) => geometry.width.min(width),
                    Err(error) => {
                        self.notice = Some(error);
                        return Task::none();
                    }
                };
                let (id, open) = window::open(window_settings("dev.enzim.Keyboard", width, HEIGHT));
                self.osk.window = Some(id);
                self.osk.letters = letters;
                self.osk.width = width;
                open.map(Message::Opened)
            }
            OskMessage::Layout(labels) => {
                self.osk.letters = OskLetters::from_labels(&labels);
                Task::none()
            }
            OskMessage::Text(text) => {
                // Shift applies to one key, as on a phone.
                self.osk.shift = false;
                send(Box::new(move || {
                    enzimos_shell::virtual_keyboard::type_text(&text)
                }))
            }
            OskMessage::Key(key) => {
                send(Box::new(move || enzimos_shell::virtual_keyboard::press(key)))
            }
            OskMessage::Shift => {
                self.osk.shift = !self.osk.shift;
                Task::none()
            }
            OskMessage::Symbols => {
                self.osk.symbols = !self.osk.symbols;
                self.osk.shift = false;
                Task::none()
            }
            OskMessage::Close => {
                self.osk.placing = false;
                self.osk.shift = false;
                self.osk
                    .window
                    .take()
                    .map_or_else(Task::none, window::close)
            }
            OskMessage::Sent(Ok(())) => Task::none(),
            OskMessage::Sent(Err(error)) => {
                self.notice = Some(error);
                Task::none()
            }
        }
    }

    pub(crate) fn osk_window(&mut self, event: &window::Event) -> Task<Message> {
        match event {
            window::Event::Closed => self.osk_message(OskMessage::Close),
            _ => Task::none(),
        }
    }

    pub(crate) fn osk_view(&self, id: window::Id) -> Option<Element<'_, Message>> {
        if !self.osk.owns(id) {
            return None;
        }
        let palette = self.window_tokens(Some(id)).palette;
        let (accent, text) = (palette.accent, palette.text);
        let rows = if self.osk.symbols {
            SYMBOLS.map(|line| line.chars().map(String::from).collect())
        } else {
            self.osk.letters.rows.clone()
        };
        let scale = key_scale(&rows, self.osk.symbols, self.osk.width);
        let horizontal_gap = GAP * scale;
        let face = move |label: String, message: OskMessage, width: f32, active: bool| {
            let face = container(
                enz_text(label)
                    .size_px(enzui_theme::text_scale::effective().apply_px(17.0))
                    .into_element(),
            )
            .center_x(width)
            .center_y(44)
            .style(move |_| container::Style {
                background: Some(
                    if active {
                        iced::Color { a: 0.35, ..accent }
                    } else {
                        iced::Color { a: 0.08, ..text }
                    }
                    .into(),
                ),
                border: iced::Border {
                    radius: 8.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            });
            enzui_widgets::clickable::enz_clickable(face, Message::Osk(message))
        };
        let key = |label: String,
                   message: OskMessage,
                   width: f32,
                   active: bool,
                   name: &str|
         -> Element<'_, Message> {
            face(label, message, width * scale, active)
                .aria_label(name.to_owned())
                .id(format!("osk-{name}").into())
                .into_element()
        };
        let mut holds = Vec::new();
        let mut keys = column![].spacing(GAP).align_x(iced::Alignment::Center);
        for (index, line) in rows.iter().enumerate() {
            let mut keyrow = row![].spacing(horizontal_gap);
            if index == 3 && !self.osk.symbols {
                keyrow = keyrow.push(key(
                    "⇧".into(),
                    OskMessage::Shift,
                    WIDE_KEY,
                    self.osk.shift,
                    enzimos_shell::i18n::tr("shell-key-shift"),
                ));
            }
            let first = usize::from(index == 3 && !self.osk.symbols);
            for (place, c) in line.iter().enumerate() {
                let label = if self.osk.shift {
                    shifted(c)
                } else {
                    c.clone()
                };
                let letters = held_letters(&label);
                if !letters.is_empty() {
                    holds.push(((index, first + place), Hold::Letters(letters)));
                }
                keyrow = keyrow.push(key(
                    label.clone(),
                    OskMessage::Text(label.clone()),
                    KEY,
                    false,
                    &label,
                ));
            }
            if index == 3 {
                holds.push((
                    (index, first + line.len()),
                    Hold::Repeat(Message::Osk(OskMessage::Key(Named::Backspace))),
                ));
                keyrow = keyrow.push(key(
                    "⌫".into(),
                    OskMessage::Key(Named::Backspace),
                    WIDE_KEY,
                    false,
                    enzimos_shell::i18n::tr("shell-key-backspace"),
                ));
            }
            keys = keys.push(keyrow);
        }
        let [symbols, tab, space, left, right, enter, close] = BOTTOM_KEYS;
        keys = keys.push(
            row![
                key(
                    if self.osk.symbols {
                        "abc".into()
                    } else {
                        "#+=".into()
                    },
                    OskMessage::Symbols,
                    symbols,
                    false,
                    enzimos_shell::i18n::tr("shell-key-symbols")
                ),
                key(
                    "⇥".into(),
                    OskMessage::Key(Named::Tab),
                    tab,
                    false,
                    enzimos_shell::i18n::tr("shell-tab")
                ),
                key(
                    " ".into(),
                    OskMessage::Text(" ".into()),
                    space,
                    false,
                    enzimos_shell::i18n::tr("shell-key-space")
                ),
                key(
                    "←".into(),
                    OskMessage::Key(Named::Left),
                    left,
                    false,
                    enzimos_shell::i18n::tr("shell-left")
                ),
                key(
                    "→".into(),
                    OskMessage::Key(Named::Right),
                    right,
                    false,
                    enzimos_shell::i18n::tr("shell-right")
                ),
                key(
                    "↵".into(),
                    OskMessage::Key(Named::Enter),
                    enter,
                    false,
                    enzimos_shell::i18n::tr("shell-enter")
                ),
                key(
                    "✕".into(),
                    OskMessage::Close,
                    close,
                    false,
                    tr("shell-hide-keyboard")
                ),
            ]
            .spacing(horizontal_gap),
        );
        for (index, arrow) in [(3, Named::Left), (4, Named::Right)] {
            holds.push((
                (rows.len(), index),
                Hold::Repeat(Message::Osk(OskMessage::Key(arrow))),
            ));
        }
        let (pane, rim) = (palette.surface_elevated, palette.border);
        let keys = HeldKeys::new(
            keys,
            holds,
            (KEY * scale, horizontal_gap),
            move |letter, width, active| {
                face(
                    letter.clone(),
                    OskMessage::Text(letter.clone()),
                    width,
                    active,
                )
                .id(format!("osk-held-{letter}").into())
                .aria_label(letter)
                .into_element()
            },
            move |row| {
                container(row)
                    .style(move |_| container::Style {
                        background: Some(pane.into()),
                        border: iced::Border {
                            radius: 12.0.into(),
                            width: 1.0,
                            color: rim,
                        },
                        shadow: iced::Shadow {
                            color: iced::Color::from_rgba(0.0, 0.0, 0.0, 0.25),
                            offset: iced::Vector::new(0.0, 2.0),
                            blur_radius: 10.0,
                        },
                        ..Default::default()
                    })
                    .into()
            },
            |letter| Message::Osk(OskMessage::Text(letter)),
        );
        let body = container(keys)
            .center(Length::Fill)
            .style(move |_| container::Style {
                text_color: Some(text),
                ..Default::default()
            });
        Some(self.transient_glass(id, body, 18.0))
    }
}
