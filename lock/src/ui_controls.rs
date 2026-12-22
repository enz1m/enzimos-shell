use super::*;
use enzimos_shell::osk_letters::{OskLetters, shifted};
use iced::widget::{column, row, stack};

impl Ui {
    pub(super) fn on_screen_keyboard<'a>(
        &'a self,
        glass: &Glass,
        alpha: f32,
        size: OskSize,
    ) -> Element<'a, Message> {
        let key = |label: String, message: Option<Message>, width: f32, active: bool| {
            key(
                glass.ink,
                label,
                if self.keyboard { message } else { None },
                width * size.width,
                size.height,
                alpha,
                active,
            )
        };
        const SYMBOLS: [&str; 4] = ["!@#$%^&*()", "-_=+[]{}\\|", ";:'\",.<>/?", "`~€£¥§°"];
        let us = OskLetters::default();
        let rows = if self.symbols {
            SYMBOLS.map(|line| line.chars().map(String::from).collect())
        } else {
            self.letters.as_deref().unwrap_or(&us).rows.clone()
        };
        let gap = 6.0 * size.width;
        let mut keys = column![].spacing(gap).align_x(Alignment::Center);
        for (index, line) in rows.into_iter().enumerate() {
            let mut row = row![].spacing(gap);
            if index == 3 {
                row = row.push(key(
                    if self.symbols {
                        "abc".into()
                    } else {
                        "⇧".into()
                    },
                    Some(Message::Osk(if self.symbols {
                        Osk::Symbols
                    } else {
                        Osk::Shift
                    })),
                    63.0,
                    self.shift,
                ));
            }
            for c in line {
                let label = if self.shift { shifted(&c) } else { c };
                row = row.push(key(
                    label.clone(),
                    Some(Message::Osk(Osk::Text(label))),
                    40.0,
                    false,
                ));
            }
            if index == 3 {
                row = row.push(key(
                    "⌫".into(),
                    Some(Message::Osk(Osk::Backspace)),
                    63.0,
                    false,
                ));
            }
            keys = keys.push(row);
        }
        keys = keys.push(
            row![
                key(
                    if self.symbols {
                        "ABC".into()
                    } else {
                        "123".into()
                    },
                    Some(Message::Osk(Osk::Symbols)),
                    64.0,
                    true
                ),
                key(
                    enzimos_shell::i18n::tr("shell-key-space").into(),
                    Some(Message::Osk(Osk::Text(" ".into()))),
                    314.0,
                    false
                ),
                key(
                    enzimos_shell::i18n::tr("shell-enter").into(),
                    Some(Message::Submit),
                    64.0,
                    true
                ),
            ]
            .spacing(gap),
        );
        frosted(
            glass,
            container(keys).padding(10.0 * size.width),
            14.0,
            alpha,
        )
    }
}

#[derive(Clone, Copy)]
pub(super) struct OskSize {
    pub(super) width: f32,
    pub(super) height: f32,
}

impl OskSize {
    /// Scales the keyboard to the output; `letters` widens it for layouts
    /// with more than ten keys in a row.
    pub(super) fn fitting(output: iced::Size, letters: Option<&OskLetters>) -> Self {
        let wide = letters.map_or(0.0, |letters| {
            letters
                .rows
                .iter()
                .enumerate()
                .map(|(index, row)| {
                    let keys = row.len() as f32;
                    keys * 46.0 - 6.0 + 20.0 + if index == 3 { 138.0 } else { 0.0 }
                })
                .fold(0.0, f32::max)
        });
        let width = ((output.width - 48.0) / wide.max(474.0))
            .min((output.height - 200.0) / 244.0)
            .clamp(0.4, 1.2);
        Self {
            width,
            height: 40.0 * width,
        }
    }
}

pub(super) fn key<'a>(
    ink: Ink,
    label: String,
    message: Option<Message>,
    width: f32,
    height: f32,
    alpha: f32,
    active: bool,
) -> Element<'a, Message> {
    button(
        container(
            text(label)
                .size((height * 0.39).clamp(10.0, 20.0))
                .color(ink.text(0.95 * alpha)),
        )
        .center_x(width)
        .center_y(height),
    )
    .padding(0)
    .on_press_maybe(message)
    .style(move |_, status| button::Style {
        background: Some(
            ink.wash(
                match (status, active) {
                    (button::Status::Pressed, _) => 0.36,
                    (_, true) | (button::Status::Hovered, _) => 0.26,
                    _ => 0.14,
                } * alpha,
            )
            .into(),
        ),
        border: Border {
            radius: 8.0.into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .into()
}

pub(super) fn placeholder(question: &str) -> String {
    let question = question.trim().trim_end_matches(':').trim();
    if question.is_empty() || question.eq_ignore_ascii_case("password") {
        tr("shell-enter-password").into()
    } else {
        question.to_owned()
    }
}

pub(super) fn ring(ink: Ink, focused: bool, radius: f32, alpha: f32) -> Border {
    if focused {
        Border {
            radius: radius.into(),
            width: 2.0,
            color: ink.text(0.95 * alpha),
        }
    } else {
        Border {
            radius: radius.into(),
            ..Default::default()
        }
    }
}

/// Text drawn on the lock's glass: white on the dark glass, slate on the
/// light glass over a light backdrop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ink {
    pub light: bool,
}

impl Ink {
    pub(crate) fn text(self, alpha: f32) -> Color {
        if self.light {
            let [r, g, b] = crate::legibility::DARK;
            Color::from_rgba(r, g, b, alpha)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, alpha)
        }
    }

    /// The fill of a control on the glass, given as its strength on the dark
    /// glass; slate reads stronger, so the light glass takes less of it.
    pub(crate) fn wash(self, alpha: f32) -> Color {
        self.text(if self.light { alpha * 0.45 } else { alpha })
    }
}

/// The lock's glass: its material, and over a light backdrop the light
/// theme it takes.
#[derive(Clone)]
pub(crate) struct Glass {
    pub material: LockMaterial,
    pub light: Option<iced::Theme>,
    pub ink: Ink,
}

impl Glass {
    pub(crate) fn new(material: LockMaterial, light: Option<&iced::Theme>) -> Self {
        Self {
            material,
            light: light.cloned(),
            ink: Ink {
                light: light.is_some(),
            },
        }
    }
}

pub(super) fn frosted<'a>(
    glass: &Glass,
    content: impl Into<Element<'a, Message>>,
    radius: f32,
    alpha: f32,
) -> Element<'a, Message> {
    use enzui_theme::{GlassInk, MaterialStyle};
    let material = glass.material;
    let light = glass.ink.light;
    if material == LockMaterial::Simple {
        return container(content)
            .style(move |theme| {
                let accent = enzui_widgets::theme_lookup::palette(theme).accent;
                let (base, mix) = if light {
                    ([0.925, 0.93, 0.945], 0.06)
                } else {
                    ([0.075, 0.085, 0.11], 0.12)
                };
                container::Style {
                    background: Some(
                        Color::from_rgba(
                            base[0] + accent.r * mix,
                            base[1] + accent.g * mix,
                            (base[2] + accent.b * mix).min(1.0),
                            alpha,
                        )
                        .into(),
                    ),
                    border: Border {
                        radius: radius.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }
            })
            .into();
    }
    let mut tokens = MaterialStyle::Frosted.tokens();
    tokens.blur_sigma = if material == LockMaterial::Glass {
        0.0
    } else {
        9.0 * alpha
    };
    tokens.refraction = 0.05 * alpha;
    tokens.bevel_width = 4.0 * alpha;
    tokens.highlight = 0.22 * alpha;
    tokens.brightness = 0.0;
    // Labels need the backdrop rolled off towards the glass's own tone and a
    // deeper tint to stay legible.
    tokens.contrast_protection = alpha;
    tokens.tint_opacity = match (light, material == LockMaterial::Glass) {
        (false, true) => 0.22,
        (false, false) => 0.24,
        (true, true) => 0.46,
        (true, false) => 0.52,
    } * alpha;
    let surface = enzui_widgets::glass::enz_glass(content)
        .style(MaterialStyle::Frosted)
        .material_tokens(tokens)
        .radius(radius)
        .elevation(0);
    match &glass.light {
        // Theme ink keeps the light theme's pale glass behind the slate labels.
        Some(theme) => {
            iced::widget::themer(Some(theme.clone()), surface.ink(GlassInk::Theme)).into()
        }
        None => surface.ink(GlassInk::Light).into(),
    }
}

/// The active keyboard layout inside the password field; a press moves to
/// the next layout. It matches the field's other 30-pixel controls.
pub(super) fn layout_badge<'a>(
    ink: Ink,
    code: String,
    focused: bool,
    alpha: f32,
) -> Element<'a, Message> {
    button(
        container(
            text(code)
                .size(13)
                .font(iced::Font {
                    weight: iced::font::Weight::Semibold,
                    ..iced::Font::DEFAULT
                })
                .color(ink.text(0.95 * alpha)),
        )
        .center_x(44)
        .center_y(30),
    )
    .padding(0)
    .on_press(Message::NextLayout)
    .style(move |_, status| button::Style {
        background: Some(
            ink.wash(
                match status {
                    button::Status::Hovered | button::Status::Pressed => 0.28,
                    _ => 0.16,
                } * alpha,
            )
            .into(),
        ),
        border: ring(ink, focused, 15.0, alpha),
        ..Default::default()
    })
    .into()
}

fn hover(ink: Ink, status: button::Status, strength: f32) -> Option<iced::Background> {
    matches!(status, button::Status::Hovered | button::Status::Pressed)
        .then(|| ink.wash(strength).into())
}

pub(super) fn chevron<'a>(
    glass: &Glass,
    glyph: &'a str,
    message: Message,
    alpha: f32,
    focused: bool,
) -> Element<'a, Message> {
    let ink = glass.ink;
    frosted(
        glass,
        button(
            container(icon(ink, glyph, 18.0, alpha))
                .center_x(32)
                .center_y(32),
        )
        .padding(0)
        .on_press(message)
        .style(move |_, status| button::Style {
            background: hover(ink, status, 0.16 * alpha),
            border: ring(ink, focused, 16.0, alpha),
            ..Default::default()
        }),
        16.0,
        alpha,
    )
}

pub(super) fn chip<'a>(
    glass: &Glass,
    label: String,
    message: Option<Message>,
    alpha: f32,
    focused: bool,
) -> Element<'a, Message> {
    let ink = glass.ink;
    frosted(
        glass,
        button(text(label).size(13).color(ink.text(0.92 * alpha)))
            .padding([7, 14])
            .on_press_maybe(message)
            .style(move |_, status| button::Style {
                background: hover(ink, status, 0.10 * alpha),
                border: ring(ink, focused, 15.0, alpha),
                text_color: ink.text(0.92 * alpha),
                ..Default::default()
            }),
        15.0,
        alpha,
    )
}

pub(super) fn icon<'a>(ink: Ink, name: &str, size: f32, alpha: f32) -> Element<'a, Message> {
    enzui_widgets::icon::enz_icon(name)
        .size(size)
        .tint(ink.text(alpha))
        .into_element()
}

pub(super) fn icon_button<'a>(
    glass: &Glass,
    name: &str,
    message: Message,
    alpha: f32,
    focused: bool,
) -> Element<'a, Message> {
    let ink = glass.ink;
    frosted(
        glass,
        button(
            container(icon(ink, name, 20.0, alpha))
                .center_x(40)
                .center_y(40),
        )
        .padding(0)
        .on_press(message)
        .style(move |_, status| button::Style {
            background: hover(ink, status, 0.10 * alpha),
            border: ring(ink, focused, 20.0, alpha),
            ..Default::default()
        }),
        20.0,
        alpha,
    )
}

pub(super) fn icon_chip<'a>(
    glass: &Glass,
    name: &str,
    label: &str,
    message: Message,
    alpha: f32,
    focused: bool,
    trailing: bool,
) -> Element<'a, Message> {
    let ink = glass.ink;
    let label = text(label.to_owned()).size(13).color(ink.text(alpha));
    let content = if trailing {
        row![label, icon(ink, name, 14.0, alpha)]
    } else {
        row![icon(ink, name, 16.0, alpha), label]
    };
    frosted(
        glass,
        button(content.spacing(8).align_y(Alignment::Center))
            .padding([9, 14])
            .on_press(message)
            .style(move |_, status| button::Style {
                background: hover(ink, status, 0.10 * alpha),
                border: ring(ink, focused, 18.0, alpha),
                ..Default::default()
            }),
        18.0,
        alpha,
    )
}

impl Ui {
    pub(super) fn power_popup(
        &self,
        glass: &Glass,
        content: f32,
        size: iced::Size,
    ) -> Element<'_, Message> {
        let progress = ease_out(self.power_reveal);
        let alpha = content * progress;
        let light = glass.ink;
        let option = |name: &str, title: &str, target: Target, destructive: bool| {
            let ink = match (destructive, light.light) {
                (true, false) => Color::from_rgba(1.0, 0.64, 0.62, alpha),
                (true, true) => Color::from_rgba(0.70, 0.13, 0.12, alpha),
                (false, false) => Color::from_rgba(0.96, 0.96, 0.99, alpha),
                (false, true) => light.text(alpha),
            };
            let glyph = enzui_widgets::icon::enz_icon(name)
                .size(18.0)
                .tint(ink)
                .into_element::<Message>();
            button(
                row![
                    container(glyph).center_x(28).center_y(28),
                    text(title.to_owned()).size(14).color(ink),
                    Space::new().width(Length::Fill)
                ]
                .spacing(9)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([8, 10])
            .on_press_maybe(self.power_menu.then(|| target.message()))
            .style(move |_, status| button::Style {
                background: hover(light, status, 0.09 * alpha),
                border: ring(
                    light,
                    self.focus_visible && self.target == target,
                    12.0,
                    alpha,
                ),
                ..Default::default()
            })
        };
        let divider = container(Space::new().height(1).width(Length::Fill)).style(move |_| {
            container::Style {
                background: Some(light.wash(0.10 * alpha).into()),
                ..Default::default()
            }
        });
        let card = frosted(
            glass,
            container(
                column![
                    option(
                        "moon",
                        enzimos_shell::i18n::tr("shell-sleep"),
                        Target::Sleep,
                        false
                    ),
                    option(
                        "rotate-cw",
                        enzimos_shell::i18n::tr("shell-restart"),
                        Target::Restart,
                        false
                    ),
                    container(divider).padding([5, 10]),
                    option("power", tr("shell-shut-down-3"), Target::PowerOff, true),
                ]
                .spacing(2),
            )
            .width((size.width - 48.0).min(248.0))
            .padding(10)
            .style(move |_| container::Style {
                background: None,
                border: Border {
                    radius: 22.0.into(),
                    width: 1.0,
                    color: if light.light {
                        light.text(0.10 * alpha)
                    } else {
                        Color::from_rgba(0.9, 0.92, 1.0, 0.20 * alpha)
                    },
                },
                shadow: Shadow {
                    color: Color::from_rgba(
                        0.0,
                        0.0,
                        0.0,
                        if light.light { 0.18 } else { 0.38 } * alpha,
                    ),
                    offset: Vector::new(0.0, 10.0),
                    blur_radius: 36.0,
                },
                ..Default::default()
            }),
            22.0,
            alpha,
        );
        let outside: Element<'_, Message> = if self.power_menu {
            iced::widget::mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
                .on_press(Message::TogglePower)
                .into()
        } else {
            Space::new().width(Length::Fill).height(Length::Fill).into()
        };
        stack![
            outside,
            container(iced::widget::mouse_area(card).on_press(Message::Noop))
                .padding(iced::Padding::new(24.0).bottom(76.0 - 10.0 * (1.0 - progress)))
                .align_right(Length::Fill)
                .align_bottom(Length::Fill)
        ]
        .into()
    }
}
