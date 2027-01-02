use super::*;
use enzimos_shell::osk_hold::{HeldKeys, Hold};
use enzimos_shell::osk_letters::{OskLetters, held_letters, shifted};
use enzui_widgets::focus_button::{FocusButton, FocusStatus, focus_button_maybe};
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
        let mut holds = Vec::new();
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
            let first = usize::from(index == 3);
            if index == 3 {
                holds.push((
                    (index, first + line.len()),
                    Hold::Repeat(Message::Osk(Osk::Backspace)),
                ));
            }
            for (place, c) in line.into_iter().enumerate() {
                let label = if self.shift { shifted(&c) } else { c };
                let letters = held_letters(&label);
                if !letters.is_empty() {
                    holds.push(((index, first + place), Hold::Letters(letters)));
                }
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
        if !self.keyboard {
            holds.clear();
        }
        let (pane, ink) = (*glass, glass.ink);
        let keys = HeldKeys::new(
            keys,
            holds,
            (40.0 * size.width, gap),
            move |letter, width, active| {
                let message = Message::Osk(Osk::Text(letter.clone()));
                self::key(
                    ink,
                    letter,
                    Some(message),
                    width,
                    size.height,
                    alpha,
                    active,
                )
            },
            move |row| frosted(&pane, row, 11.0, alpha),
            |letter| Message::Osk(Osk::Text(letter)),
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
    /// The height of the whole keyboard panel.
    pub(super) fn panel(self) -> f32 {
        5.0 * self.height + 44.0 * self.width
    }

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
    let label = container(
        text(label)
            .size((height * 0.39).clamp(10.0, 20.0))
            .color(ink.text(0.95 * alpha)),
    )
    .center_x(width)
    .center_y(height);
    let rest = if active { 0.24 } else { 0.13 };
    control(ink, label, message, 8.0, rest, false, alpha).into()
}

pub(super) fn placeholder(question: &str) -> String {
    let question = question.trim().trim_end_matches(':').trim();
    if question.is_empty() || question.eq_ignore_ascii_case("password") {
        tr("shell-enter-password").into()
    } else {
        question.to_owned()
    }
}

/// Colours drawn on the lock's glass: pale on dark glass, slate on light glass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ink {
    /// Light glass, which takes slate ink.
    pub light: bool,
    pub accent: Color,
    /// The accent as the fill of a lit button, under `on_accent`.
    pub fill: Color,
    pub on_accent: Color,
    /// The ring of the field after a refusal.
    pub alert: Color,
    danger: Color,
    warning: Color,
    success: Color,
    /// State changes land at once instead of fading.
    pub still: bool,
}

impl Ink {
    pub(crate) fn new(palette: &enzui_theme::Palette, light: bool, high_contrast: bool) -> Self {
        use enzui_theme::Palette;
        // Mid-tones of the two glasses. Dark glass is mostly darker still, so its accent,
        // which only rings and fills, need not be washed out for it.
        let (glass, ring) = if light { (0.78, 0.78) } else { (0.35, 0.27) };
        let read = |on: f32, color, target| {
            Palette::with_contrast_on(Color::from_rgb(on, on, on), color, target)
        };
        let accent = read(ring, palette.accent, 3.0);
        // White marks the lit button, unless the accent is too pale to carry it.
        let on_accent = palette.clone().with_accent(accent).on_accent();
        let pale = Palette::with_contrast_on(Color::WHITE, accent, 2.6) != accent;
        let mut ink = Self {
            light,
            accent,
            fill: if pale {
                accent
            } else {
                Palette::with_contrast_on(Color::WHITE, accent, 3.4)
            },
            on_accent: if pale { on_accent } else { Color::WHITE },
            alert: read(ring, palette.danger, 3.0),
            danger: read(glass, palette.tone_error_fg, 4.5),
            warning: read(glass, palette.tone_warning_fg, 4.5),
            success: read(glass, palette.tone_success_fg, 4.5),
            still: false,
        };
        if high_contrast {
            ink.accent = ink.text(1.0);
            ink.alert = ink.danger;
            ink.fill = ink.accent;
            ink.on_accent = if light { Color::WHITE } else { Color::BLACK };
        }
        ink
    }

    pub(crate) fn text(self, alpha: f32) -> Color {
        if self.light {
            Color::from_rgba(0.115, 0.140, 0.205, alpha)
        } else {
            Color::from_rgba(0.965, 0.972, 0.99, alpha)
        }
    }

    /// Placeholders and second lines.
    pub(crate) fn quiet(self, alpha: f32) -> Color {
        self.text(if self.light { 0.86 } else { 0.78 } * alpha)
    }

    pub(crate) fn danger(self, alpha: f32) -> Color {
        self.danger.scale_alpha(alpha)
    }

    pub(crate) fn warning(self, alpha: f32) -> Color {
        self.warning.scale_alpha(alpha)
    }

    pub(crate) fn success(self, alpha: f32) -> Color {
        self.success.scale_alpha(alpha)
    }

    /// The fill of a control on the glass, given as its strength on the dark
    /// glass; slate reads stronger, so the light glass takes less of it.
    pub(crate) fn wash(self, alpha: f32) -> Color {
        self.text(if self.light { alpha * 0.55 } else { alpha })
    }
}

/// The lock's glass: its material, and the ink of its light or dark version.
#[derive(Clone, Copy)]
pub(crate) struct Glass {
    pub material: LockMaterial,
    pub ink: Ink,
    /// Whether the account uses light mode, whichever ink its glass carries.
    pub light: bool,
    /// How bright the backdrop is, `0..=1`. Light glass needs less white in it over a bright
    /// one, where more would hide that it is glass.
    pub bright: f32,
}

/// The fill and ring every control on the glass shares: `rest` is its fill
/// when idle, hover and press add to it, and keyboard focus rings it.
pub(super) fn control<'a>(
    ink: Ink,
    content: impl Into<Element<'a, Message>>,
    message: Option<Message>,
    radius: f32,
    rest: f32,
    focused: bool,
    alpha: f32,
) -> FocusButton<'a, Message> {
    focus_button_maybe(content, message)
        .embedded(true)
        // The fade would trail a surface that is itself fading in.
        .reduced_motion(ink.still || alpha < 1.0)
        .style_focus(move |_, status| {
            let strength = match status {
                FocusStatus::Hovered => rest + 0.12,
                FocusStatus::Pressed => rest + 0.24,
                _ => rest,
            };
            button::Style {
                background: Some(ink.wash(strength * alpha).into()),
                border: ring(ink, focused, radius, alpha),
                text_color: ink.text(alpha),
                ..Default::default()
            }
        })
}

pub(super) fn ring(ink: Ink, focused: bool, radius: f32, alpha: f32) -> Border {
    Border {
        radius: radius.into(),
        width: 2.0,
        color: ink.accent.scale_alpha(if focused { alpha } else { 0.0 }),
    }
}

pub(super) fn frosted<'a>(
    glass: &Glass,
    content: impl Into<Element<'a, Message>>,
    radius: f32,
    alpha: f32,
) -> Element<'a, Message> {
    let light = glass.ink.light;
    raised(
        glass,
        content,
        radius,
        alpha,
        Shadow {
            color: Color::from_rgba(0.02, 0.03, 0.07, if light { 0.16 } else { 0.30 } * alpha),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 18.0,
        },
    )
}

/// [`frosted`] with its own shadow or glow.
pub(super) fn raised<'a>(
    glass: &Glass,
    content: impl Into<Element<'a, Message>>,
    radius: f32,
    alpha: f32,
    shadow: Shadow,
) -> Element<'a, Message> {
    use enzui_theme::{GlassInk, MaterialStyle};
    // Light glass is pale under dark ink and clear under pale ink.
    let (light, bright_mode) = (glass.ink.light, glass.light);
    let simple = glass.material == LockMaterial::Simple;
    let rim = move |background| container::Style {
        background,
        border: Border {
            radius: radius.into(),
            width: 1.0,
            color: Color::from_rgba(
                1.0,
                1.0,
                1.0,
                if light {
                    0.50
                } else if bright_mode {
                    0.30
                } else {
                    0.16
                } * alpha,
            ),
        },
        ..Default::default()
    };
    let surface: Element<'a, Message> = if simple {
        container(content)
            .style(move |theme| {
                let accent = enzui_widgets::theme_lookup::palette(theme).accent;
                let (base, mix) = if light {
                    ([0.925, 0.93, 0.945], 0.06)
                } else {
                    ([0.075, 0.085, 0.11], 0.12)
                };
                rim(Some(
                    Color::from_rgba(
                        base[0] + accent.r * mix,
                        base[1] + accent.g * mix,
                        (base[2] + accent.b * mix).min(1.0),
                        alpha,
                    )
                    .into(),
                ))
            })
            .into()
    } else {
        let clear = glass.material == LockMaterial::Glass;
        let mut tokens = MaterialStyle::Frosted.tokens();
        tokens.blur_sigma = if clear { 4.0 } else { 14.0 } * alpha;
        tokens.refraction = 0.30 * alpha;
        tokens.bevel_width = 9.0 * alpha;
        tokens.highlight = if glass.light { 0.34 } else { 0.26 } * alpha;
        tokens.saturation = 1.0
            + if glass.light {
                0.60 * (1.0 - glass.bright)
            } else {
                0.35
            } * alpha;
        tokens.brightness = 0.0;
        // Labels need the backdrop rolled off towards the glass's own tone.
        tokens.contrast_protection = alpha;
        tokens.tint_opacity = match (light, clear) {
            (true, true) => 0.32,
            (true, false) => 0.42,
            (false, true) if glass.light => 0.50,
            (false, false) if glass.light => 0.62,
            (false, true) => 0.22 + 0.32 * glass.bright,
            (false, false) => 0.32 + 0.24 * glass.bright,
        } * alpha;
        let tint = if light {
            // White glass on a white picture would vanish, so there it is faintly blue.
            let shade = |full: f32| 1.0 - (1.0 - full) * glass.bright;
            Color::from_rgb(shade(0.80), shade(0.85), shade(0.93))
        } else if glass.light {
            Color::from_rgb(0.34, 0.38, 0.47)
        } else {
            Color::from_rgb(0.11, 0.13, 0.18)
        };
        enzui_widgets::glass::enz_glass(container(content).style(move |_| rim(None)))
            .tint(tint)
            .style(MaterialStyle::Frosted)
            .material_tokens(tokens)
            .radius(radius)
            .elevation(0)
            .ink(if light {
                GlassInk::Dark
            } else {
                GlassInk::Light
            })
            .into()
    };
    container(surface)
        .style(move |_| container::Style {
            border: Border {
                radius: radius.into(),
                ..Default::default()
            },
            shadow,
            ..Default::default()
        })
        .into()
}

/// The active keyboard layout inside the password field; a press moves to
/// the next layout. It matches the field's other 30-pixel controls.
pub(super) fn layout_badge<'a>(
    ink: Ink,
    code: String,
    focused: bool,
    alpha: f32,
) -> Element<'a, Message> {
    let label = container(
        text(code)
            .size(13)
            .font(face(iced::font::Weight::Semibold))
            .color(ink.text(alpha)),
    )
    .center_x(44)
    .center_y(30);
    control(
        ink,
        label,
        Some(Message::NextLayout),
        15.0,
        0.12,
        focused,
        alpha,
    )
    .into()
}

/// The desktop's text face at `weight`. A bare weight would fall through the
/// generic family to whichever installed face has it.
pub(super) fn face(weight: iced::font::Weight) -> iced::Font {
    iced::Font {
        family: iced::font::Family::Name(enzimos_shell::font_settings::default_sans()),
        weight,
        ..Default::default()
    }
}

pub(super) fn chevron<'a>(
    glass: &Glass,
    glyph: &'a str,
    message: Message,
    alpha: f32,
    focused: bool,
) -> Element<'a, Message> {
    let glyph = container(icon(glass.ink, glyph, 18.0, alpha))
        .center_x(32)
        .center_y(32);
    frosted(
        glass,
        control(glass.ink, glyph, Some(message), 16.0, 0.0, focused, alpha),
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
    let label = text(label)
        .size(13)
        .font(face(iced::font::Weight::Medium))
        .color(glass.ink.text(0.95 * alpha));
    frosted(
        glass,
        control(glass.ink, label, message, 15.0, 0.0, focused, alpha).padding([7, 14]),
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
    open: bool,
) -> Element<'a, Message> {
    let glyph = container(icon(glass.ink, name, 20.0, alpha))
        .center_x(40)
        .center_y(40);
    let rest = if open { 0.16 } else { 0.0 };
    frosted(
        glass,
        control(glass.ink, glyph, Some(message), 20.0, rest, focused, alpha),
        20.0,
        alpha,
    )
}

/// The line under the field. Its glass keeps it legible over any wallpaper.
pub(super) fn status_chip<'a>(
    glass: &Glass,
    status: String,
    tint: Color,
    alpha: f32,
) -> Element<'a, Message> {
    let line = text(status)
        .size(13)
        .font(face(iced::font::Weight::Medium))
        .color(tint)
        .align_x(iced::alignment::Horizontal::Center);
    frosted(
        glass,
        container(line).padding([5, 12]).center_y(Length::Shrink),
        STATUS_HEIGHT * 0.5,
        alpha,
    )
}

/// One account in the chooser; the current one is lit in the accent colour.
pub(super) fn account_button<'a>(
    ink: Ink,
    item: Element<'a, Message>,
    message: Message,
    current: bool,
    alpha: f32,
) -> Element<'a, Message> {
    control(ink, item, Some(message), 20.0, 0.0, current, alpha)
        .style_focus(move |_, status| {
            let extra = match status {
                FocusStatus::Hovered => 0.10,
                FocusStatus::Pressed => 0.20,
                _ => 0.0,
            };
            let fill = if current {
                ink.accent.scale_alpha((0.20 + extra) * alpha)
            } else {
                ink.wash(extra * alpha)
            };
            button::Style {
                background: Some(fill.into()),
                border: Border {
                    width: 1.5,
                    ..ring(ink, current, 20.0, alpha)
                },
                ..Default::default()
            }
        })
        .width(300)
        .padding([8, 14])
        .content_align_x(Alignment::Start)
        .into()
}

/// A corner button's label, its icon, and whether the icon follows the label.
pub(super) struct Caption<'a> {
    pub icon: &'a str,
    pub label: &'a str,
    pub trailing: bool,
    /// What the button opens is open.
    pub open: bool,
}

pub(super) fn icon_chip<'a>(
    glass: &Glass,
    caption: &Caption<'_>,
    message: Message,
    alpha: f32,
    focused: bool,
) -> Element<'a, Message> {
    let ink = glass.ink;
    let label = text(caption.label.to_owned())
        .size(13)
        .font(face(iced::font::Weight::Medium))
        .color(ink.text(0.95 * alpha));
    let content = if caption.trailing {
        row![label, icon(ink, caption.icon, 14.0, 0.85 * alpha)]
    } else {
        row![icon(ink, caption.icon, 16.0, alpha), label]
    };
    let rest = if caption.open { 0.16 } else { 0.0 };
    frosted(
        glass,
        control(
            ink,
            content.spacing(8).align_y(Alignment::Center),
            Some(message),
            18.0,
            rest,
            focused,
            alpha,
        )
        .padding([9, 14]),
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
        let ink = glass.ink;
        let option = |name: &str, title: &str, target: Target, destructive: bool| {
            let tint = if destructive {
                ink.danger(alpha)
            } else {
                ink.text(alpha)
            };
            let glyph = enzui_widgets::icon::enz_icon(name)
                .size(18.0)
                .tint(tint)
                .into_element::<Message>();
            let focused = self.focus_visible && self.target == target;
            control(
                ink,
                row![
                    container(glyph).center_x(28).center_y(28),
                    text(title.to_owned())
                        .size(14)
                        .font(face(iced::font::Weight::Medium))
                        .color(tint),
                    Space::new().width(Length::Fill)
                ]
                .spacing(9)
                .align_y(Alignment::Center),
                self.power_menu.then(|| target.message()),
                12.0,
                0.0,
                focused,
                alpha,
            )
            .width(Length::Fill)
            .padding([8, 10])
        };
        let divider = container(Space::new().height(1).width(Length::Fill)).style(move |_| {
            container::Style {
                background: Some(ink.wash(0.16 * alpha).into()),
                ..Default::default()
            }
        });
        let menu = container(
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
        .padding(10);
        let card = raised(
            glass,
            menu,
            22.0,
            alpha,
            Shadow {
                color: Color::from_rgba(
                    0.02,
                    0.03,
                    0.07,
                    if ink.light { 0.22 } else { 0.40 } * alpha,
                ),
                offset: Vector::new(0.0, 10.0),
                blur_radius: 36.0,
            },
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
