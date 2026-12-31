use super::{CaptureAction, CaptureMessage, Kind, Message, Problem, Reading, Shell};
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    clickable::enz_clickable_with_status,
    spinner::enz_spinner,
    text::{TextSize, enz_text},
    toolbar_icon::enz_toolbar_icon,
    view_switcher::{SwitcherPage, enz_view_switcher},
};
use iced::widget::{Space, column, container, mouse_area, row, stack};
use iced::{Color, Element, Length, window};

impl Shell {
    pub(crate) fn capture_view(&self, id: window::Id) -> Option<Element<'_, Message>> {
        let screen = self.capture.screens.get(&id)?;
        let frame = &screen.frame;
        let action = move |action| Message::Capture(CaptureMessage::On(id, action));
        let palette = self.tokens().palette;
        let accent = palette.accent;
        let picture = if screen.pointer {
            frame
                .with_pointer
                .clone()
                .unwrap_or_else(|| frame.plain.clone())
        } else {
            frame.plain.clone()
        };
        // Draw the raw image so the first frame after upload includes the frozen desktop.
        let background: Element<'_, Message> =
            enzui_widgets::semantics_container::SemanticsContainer::leaf(
                iced::widget::image(picture)
                    .content_fit(iced::ContentFit::Fill)
                    .width(Length::Fill)
                    .height(Length::Fill),
                enzui_core::semantics::Semantics::new(enzui_core::semantics::Role::Image)
                    .label(tr("shell-the-frozen-screen")),
            )
            .into();
        let shade = || {
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(|_| container::Style {
                    background: Some(
                        Color {
                            a: 0.45,
                            ..Color::BLACK
                        }
                        .into(),
                    ),
                    ..Default::default()
                })
        };
        let fixed = |width: f32, height: f32| {
            container(Space::new())
                .width(Length::Fixed(width))
                .height(Length::Fixed(height))
                .style(|_| container::Style {
                    background: Some(
                        Color {
                            a: 0.45,
                            ..Color::BLACK
                        }
                        .into(),
                    ),
                    ..Default::default()
                })
        };
        let mask: Element<'_, Message> = match screen.selection() {
            Some(area) if screen.kind != Kind::Screen => {
                let area = area.clamped(frame.size.0, frame.size.1);
                let hole = container(Space::new())
                    .width(Length::Fixed(area.width))
                    .height(Length::Fixed(area.height))
                    .style(move |_| container::Style {
                        border: iced::Border {
                            width: 2.0,
                            color: accent,
                            radius: 0.0.into(),
                        },
                        ..Default::default()
                    });
                column![
                    fixed(frame.size.0, area.y),
                    row![
                        fixed(area.x, area.height),
                        hole,
                        shade().height(Length::Fixed(area.height))
                    ],
                    shade()
                ]
                .into()
            }
            Some(_) => Space::new().width(Length::Fill).height(Length::Fill).into(),
            None => shade().into(),
        };
        let marks: Element<'_, Message> = match screen.selection() {
            Some(area) if matches!(screen.kind, Kind::Area | Kind::Text) => {
                let area = area.clamped(frame.size.0, frame.size.1);
                const HANDLE: f32 = 10.0;
                let handle = |x: f32, y: f32| -> Element<'_, Message> {
                    iced::widget::pin(
                        container(Space::new())
                            .width(Length::Fixed(HANDLE))
                            .height(Length::Fixed(HANDLE))
                            .style(move |_| container::Style {
                                background: Some(Color::WHITE.into()),
                                border: iced::Border {
                                    width: 2.0,
                                    color: accent,
                                    radius: 2.0.into(),
                                },
                                ..Default::default()
                            }),
                    )
                    .x(x - HANDLE / 2.0)
                    .y(y - HANDLE / 2.0)
                    .into()
                };
                let (left, top) = (area.x, area.y);
                let (right, bottom) = (area.x + area.width, area.y + area.height);
                let label = format!("{} × {}", area.width.round(), area.height.round());
                let label_y = size_label_y(
                    top,
                    bottom,
                    frame.size.1 - self.capture_controls_height(frame.size.0),
                );
                let size = iced::widget::pin(
                    container(
                        enz_text(label)
                            .size(TextSize::Footnote)
                            .weight_rung(enzui_theme::WeightRung::Medium)
                            .color(Color::WHITE)
                            .into_element(),
                    )
                    .padding([3, 8])
                    .style(move |_| container::Style {
                        background: Some(accent.into()),
                        border: iced::Border {
                            radius: 999.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
                )
                .x((right - 96.0).max(left))
                .y(label_y);
                stack![
                    handle(left, top),
                    handle(right, top),
                    handle(left, bottom),
                    handle(right, bottom),
                    size,
                ]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
            }
            _ => Space::new().width(Length::Fill).height(Length::Fill).into(),
        };
        // Recognized words, tinted; selected words more strongly.
        let words: Element<'_, Message> = match &screen.reading {
            Reading::Ready(selection) if screen.kind == Kind::Text => {
                let mut layer = iced::widget::Stack::new()
                    .width(Length::Fill)
                    .height(Length::Fill);
                let area = screen
                    .selection()
                    .map(|area| area.clamped(frame.size.0, frame.size.1));
                for (index, word) in selection.page.words.iter().enumerate() {
                    let selected = selection.selected(index);
                    let pad = 2.0;
                    let padded = enzimos_shell::capture::Rect {
                        x: word.rect.x - pad,
                        y: word.rect.y - pad,
                        width: word.rect.width + pad * 2.0,
                        height: word.rect.height + pad * 2.0,
                    };
                    // A word the selection edge cuts is highlighted up to the edge.
                    let Some(rect) =
                        area.map_or(Some(padded), |area| super::text::overlap(padded, area))
                    else {
                        continue;
                    };
                    layer = layer.push(
                        iced::widget::pin(
                            container(Space::new())
                                .width(Length::Fixed(rect.width))
                                .height(Length::Fixed(rect.height))
                                .style(move |_| container::Style {
                                    background: Some(
                                        Color {
                                            a: if selected { 0.45 } else { 0.16 },
                                            ..accent
                                        }
                                        .into(),
                                    ),
                                    border: iced::Border {
                                        width: if selected { 0.0 } else { 1.0 },
                                        color: Color { a: 0.55, ..accent },
                                        radius: 3.0.into(),
                                    },
                                    ..Default::default()
                                }),
                        )
                        .x(rect.x)
                        .y(rect.y),
                    );
                }
                layer.into()
            }
            _ => Space::new().width(Length::Fill).height(Length::Fill).into(),
        };
        let surface = mouse_area(stack![background, mask, words, marks])
            .on_move(move |point| action(CaptureAction::Moved(point)))
            .on_press(action(CaptureAction::Pressed))
            .on_release(action(CaptureAction::Released))
            .interaction(screen.interaction());
        let hint = match (screen.kind, screen.record) {
            (Kind::Text, _) => String::new(),
            (Kind::Area, _) => {
                tr("shell-drag-to-choose-an-area-or-move-it-with-the-arrow-keys").to_owned()
            }
            (Kind::Window, _) => {
                match screen.selected.and_then(|index| screen.windows.get(index)) {
                    Some(target) => {
                        tr!("shell-click-another-window-or-use-the-arrow-keys", "arg0" => target.title.clone())
                    }
                    None => tr("shell-there-are-no-windows-on-this-desktop").to_owned(),
                }
            }
            (Kind::Screen, false) => tr("shell-the-whole-screen").to_owned(),
            (Kind::Screen, true) => tr("shell-the-whole-screen-is-recorded").to_owned(),
        };
        let pill = |content: Element<'static, Message>| {
            container(content)
                .padding([6, 14])
                .style(move |_| container::Style {
                    background: Some(palette.surface.into()),
                    border: iced::Border {
                        radius: 999.0.into(),
                        ..Default::default()
                    },
                    text_color: Some(palette.text),
                    ..Default::default()
                })
        };
        let recorded = if screen.record {
            tr("shell-the-pointer-is-recorded")
        } else {
            ""
        };
        let hint: Element<'_, Message> = if screen.kind == Kind::Text {
            self.text_hint(screen, &action, palette.clone())
        } else {
            let keys = if screen.record {
                tr!("shell-enter-records-esc-closes", "arg0" => hint, "arg1" => recorded.to_owned())
            } else {
                tr!("shell-enter-captures-esc-closes", "arg0" => hint, "arg1" => recorded.to_owned())
            };
            pill(enz_text(keys).size(TextSize::Footnote).into_element()).into()
        };
        let modes = enz_view_switcher(
            vec![
                SwitcherPage::new("screenshot", enzimos_shell::i18n::tr("shell-screenshot"))
                    .with_icon("camera"),
                SwitcherPage::new("record", enzimos_shell::i18n::tr("shell-record"))
                    .with_icon("video"),
                SwitcherPage::new("text", enzimos_shell::i18n::tr("shell-capture-text"))
                    .with_icon("scan-text"),
            ],
            if screen.kind == Kind::Text {
                2
            } else {
                usize::from(screen.record)
            },
            move |index| match index {
                0 => action(CaptureAction::Record(false)),
                1 => action(CaptureAction::Record(true)),
                _ => action(CaptureAction::Kind(Kind::Text)),
            },
        )
        .aria_label(tr("shell-screenshot-recording-or-text"))
        .selection_indicator(enzui_widgets::view_switcher::TabSelectionStyle::TranslucentAccent)
        .into_element();
        // Text always reads a dragged area, so it has no area, screen or window choice.
        let kinds: Element<'_, Message> = if screen.kind == Kind::Text {
            Space::new().into()
        } else {
            enz_view_switcher(
                vec![
                    SwitcherPage::new("area", enzimos_shell::i18n::tr("shell-area"))
                        .with_icon("square-dashed"),
                    SwitcherPage::new("screen", enzimos_shell::i18n::tr("shell-screen"))
                        .with_icon("monitor"),
                    SwitcherPage::new("window", enzimos_shell::i18n::tr("shell-window"))
                        .with_icon("app-window"),
                ],
                match screen.kind {
                    Kind::Area | Kind::Text => 0,
                    Kind::Screen => 1,
                    Kind::Window => 2,
                },
                move |index| {
                    action(CaptureAction::Kind(
                        [Kind::Area, Kind::Screen, Kind::Window][index.min(2)],
                    ))
                },
            )
            .aria_label(tr("shell-what-to-capture"))
            .selection_indicator(enzui_widgets::view_switcher::TabSelectionStyle::TranslucentAccent)
            .into_element()
        };
        // wf-recorder always records the pointer, so there is no choice to offer.
        let pointer: Element<'_, Message> = if screen.record || screen.kind == Kind::Text {
            Space::new().into()
        } else {
            enz_toolbar_icon(
                "mouse-pointer-2",
                action(CaptureAction::Pointer(!screen.pointer)),
            )
            .active(screen.pointer)
            .enabled(frame.with_pointer.is_some())
            .aria_label(tr("shell-show-the-pointer"))
            .tooltip(tr("shell-show-the-pointer"))
            .into_element()
        };
        let record = screen.record;
        // Hovering and pressing tint the button itself rather than a square
        // behind it; the clickable reports its own state to the disc.
        // Keep the shutter white in both themes to distinguish it from Stop.
        let base = if record { palette.danger } else { Color::WHITE };
        let tokens = enzui_widgets::clickable::ClickableTokens {
            hover_overlay: Color::TRANSPARENT,
            pressed_overlay: Color::TRANSPARENT,
            ..enzui_widgets::clickable::ClickableTokens::from_palette(&palette)
        };
        let shutter = enz_clickable_with_status(
            move |status| {
                container(
                    container(Space::new())
                        .width(Length::Fixed(if record { 26.0 } else { 44.0 }))
                        .height(Length::Fixed(if record { 26.0 } else { 44.0 }))
                        .style(move |_| container::Style {
                            background: Some(
                                match status.get() {
                                    enzui_widgets::focus_button::FocusStatus::Pressed => {
                                        Color { a: 0.64, ..base }
                                    }
                                    enzui_widgets::focus_button::FocusStatus::Hovered => {
                                        Color { a: 0.80, ..base }
                                    }
                                    _ => base,
                                }
                                .into(),
                            ),
                            border: iced::Border {
                                radius: if record { 13.0 } else { 22.0 }.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }),
                )
                .center_x(Length::Fixed(56.0))
                .center_y(Length::Fixed(56.0))
                .style(move |_| container::Style {
                    border: iced::Border {
                        width: 3.0,
                        color: palette.text,
                        radius: 28.0.into(),
                    },
                    ..Default::default()
                })
                .into()
            },
            action(CaptureAction::Take),
        )
        .tokens(tokens)
        .radius(28.0)
        .aria_label(if record {
            tr("shell-start-recording")
        } else {
            tr("shell-take-screenshot")
        })
        .id("capture-take".into())
        .into_element();
        // Text mode reads an area as soon as it is let go, so its action is
        // Copy all, shown from the start and enabled once there are words;
        // the toolbar keeps its width when recognition finishes.
        let shutter = if screen.kind == Kind::Text {
            let ready = matches!(
                &screen.reading,
                Reading::Ready(selection) if !selection.page.words.is_empty()
            );
            let copy = enz_button(
                tr("shell-capture-copy-all"),
                action(CaptureAction::CopyText { all: true }),
            )
            .kind(ButtonKind::Accent)
            .icon("copy")
            .enabled(ready)
            .into_element();
            // Keep the shutter's height so the toolbar does not move.
            container(copy).center_y(Length::Fixed(56.0)).into()
        } else {
            shutter
        };
        let settings = enz_toolbar_icon("settings", action(CaptureAction::Settings))
            .aria_label(tr("shell-screenshot-and-recording-settings"))
            .tooltip("")
            .into_element();
        let close = enz_toolbar_icon("x", action(CaptureAction::Close))
            .aria_label(tr("shell-close"))
            .tooltip("")
            .into_element();
        let toolbar = container(
            row![
                row![modes, kinds]
                    .spacing(TOOLBAR_SPACING)
                    .align_y(iced::Alignment::Center)
                    .wrap()
                    .align_x(iced::alignment::Horizontal::Center),
                row![pointer, shutter, settings, close]
                    .spacing(TOOLBAR_SPACING)
                    .align_y(iced::Alignment::Center),
            ]
            .spacing(TOOLBAR_SPACING)
            .align_y(iced::Alignment::Center)
            .wrap()
            .align_x(iced::alignment::Horizontal::Center),
        )
        .padding([10, 18])
        .style(move |_| container::Style {
            background: Some(palette.surface.into()),
            border: iced::Border {
                radius: 24.0.into(),
                width: 1.0,
                color: palette.border,
            },
            text_color: Some(palette.text),
            ..Default::default()
        });
        // Presses on the toolbar's own padding are not area drags.
        let controls = mouse_area(
            column![hint, toolbar]
                .spacing(10)
                .align_x(iced::Alignment::Center),
        )
        .on_press(action(CaptureAction::Ignore));
        let bottom = self.capture_controls_bottom();
        let chrome = container(controls)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(iced::alignment::Horizontal::Center)
            .align_y(iced::alignment::Vertical::Bottom)
            .padding(iced::Padding::new(32.0).bottom(bottom));
        Some(stack![surface, chrome].into())
    }

    /// The room kept below the hint and toolbar, clear of a bottom bar or dock.
    fn capture_controls_bottom(&self) -> f32 {
        let mut bottom = 32.0_f32;
        if self.bar == enzimos_shell::settings::BarEdge::Bottom {
            bottom = bottom.max(f32::from(self.metrics.bar_band()) + 12.0);
        }
        let dock = &self.dock.preferences;
        if self.dock_active() && dock.position == enzimos_shell::dock::Position::Bottom {
            bottom = bottom.max(f32::from(dock.margin) + f32::from(dock.icon_size) + 34.0);
        }
        bottom
    }

    /// How far up from the screen's bottom edge the hint and toolbar reach.
    fn capture_controls_height(&self, screen_width: f32) -> f32 {
        let tokens = enzui_widgets::view_switcher::SwitcherTokens::PILL_STRIP;
        let modes = [
            tr("shell-screenshot"),
            tr("shell-record"),
            tr("shell-capture-text"),
        ];
        let kinds = [tr("shell-area"), tr("shell-screen"), tr("shell-window")];
        let switchers = tokens.strip_width(&modes, true) + tokens.strip_width(&kinds, true);
        let second_row = if switchers + TOOLBAR_OTHER_WIDTH > screen_width {
            tokens.tab_pill_geometry().pill_height + 2.0 * tokens.padding + TOOLBAR_SPACING
        } else {
            0.0
        };
        self.capture_controls_bottom()
            + TOOLBAR_HEIGHT
            + second_row
            + CONTROLS_SPACING
            + HINT_HEIGHT
    }

    /// The pill above the toolbar in text mode: what to do next, progress
    /// while recognizing, or a way to get text recognition working.
    fn text_hint<'a>(
        &self,
        screen: &super::CaptureScreen,
        action: &(impl Fn(CaptureAction) -> Message + Copy + 'a),
        palette: enzui_theme::Palette,
    ) -> Element<'a, Message> {
        let (surface, border, ink, muted) = (
            palette.surface,
            palette.border,
            palette.text,
            palette.text_muted,
        );
        let line = |text: String| {
            enz_text(text)
                .size(TextSize::Footnote)
                .color(ink)
                .into_element()
        };
        let card = |content: Element<'a, Message>,
                    padding: [u16; 2],
                    radius: f32,
                    width: Length|
         -> Element<'a, Message> {
            container(content)
                .padding(padding)
                .width(width)
                .style(move |_| container::Style {
                    background: Some(surface.into()),
                    border: iced::Border {
                        radius: radius.into(),
                        width: 1.0,
                        color: border,
                    },
                    text_color: Some(ink),
                    ..Default::default()
                })
                .into()
        };
        let simple = |text: String| card(line(text), [6, 14], 999.0, Length::Shrink);
        match &screen.reading {
            Reading::Idle => simple(tr("shell-capture-text-choose").to_owned()),
            Reading::Working(_) => card(
                row![
                    enz_spinner().size(16.0).into_element(),
                    line(tr("shell-capture-text-reading").to_owned())
                ]
                .spacing(8)
                .align_y(iced::Alignment::Center)
                .into(),
                [6, 14],
                999.0,
                Length::Shrink,
            ),
            Reading::Ready(selection) if selection.page.words.is_empty() => {
                simple(tr("shell-capture-text-none").to_owned())
            }
            Reading::Ready(selection) if selection.copied => {
                simple(tr("shell-capture-text-copied").to_owned())
            }
            Reading::Ready(_) => simple(tr("shell-capture-text-select").to_owned()),
            Reading::Problem(Problem::Busy) => simple(tr("shell-capture-text-busy").to_owned()),
            Reading::Problem(Problem::Failed) => simple(tr("shell-capture-text-failed").to_owned()),
            Reading::Problem(problem @ (Problem::Missing { .. } | Problem::Off)) => {
                let (title, body) = match problem {
                    Problem::Missing { bytes: Some(bytes) } => (
                        tr("shell-capture-text-missing-title").to_owned(),
                        tr!("shell-capture-text-missing-size", "arg0" => bytes.div_ceil(1_000_000).to_string()),
                    ),
                    Problem::Missing { bytes: None } => (
                        tr("shell-capture-text-missing-title").to_owned(),
                        tr("shell-capture-text-missing").to_owned(),
                    ),
                    _ => (
                        tr("shell-capture-text-off-title").to_owned(),
                        tr("shell-capture-text-off").to_owned(),
                    ),
                };
                card(
                    row![
                        enzui_widgets::icon::enz_icon("scan-text")
                            .size(28.0)
                            .into_element(),
                        column![
                            enz_text(title)
                                .size(TextSize::Body)
                                .weight_rung(enzui_theme::WeightRung::Medium)
                                .into_element(),
                            enz_text(body)
                                .size(TextSize::Footnote)
                                .color(muted)
                                .into_element(),
                        ]
                        .spacing(2)
                        .width(Length::Fill),
                        enz_button(
                            tr("shell-capture-text-open-settings"),
                            action(CaptureAction::GetTextModel),
                        )
                        .kind(ButtonKind::Accent)
                        .into_element(),
                    ]
                    .spacing(12)
                    .align_y(iced::Alignment::Center)
                    .into(),
                    [12, 16],
                    18.0,
                    Length::Fixed(520.0),
                )
            }
        }
    }
}

/// The toolbar's height: the shutter, its padding and border.
const TOOLBAR_HEIGHT: f32 = 56.0 + 2.0 * 10.0 + 2.0;
/// The gap between the toolbar's controls, and between its rows on a narrow screen.
const TOOLBAR_SPACING: f32 = 14.0;
/// What the toolbar and the margins beside it take besides the two switchers.
const TOOLBAR_OTHER_WIDTH: f32 =
    3.0 * 36.0 + 56.0 + 5.0 * TOOLBAR_SPACING + 2.0 * 18.0 + 2.0 * 32.0;
/// The gap between the hint and the toolbar.
const CONTROLS_SPACING: f32 = 10.0;
/// The tallest hint pill.
const HINT_HEIGHT: f32 = 34.0;
/// The size badge's height and its gap from the selection.
const SIZE_LABEL_HEIGHT: f32 = 24.0;
const SIZE_LABEL_GAP: f32 = 8.0;

/// Where the size badge goes: below the selection, above it when the hint and
/// toolbar starting at `controls_top` would cover it there, and otherwise inside
/// the selection's lower edge.
fn size_label_y(top: f32, bottom: f32, controls_top: f32) -> f32 {
    let below = bottom + SIZE_LABEL_GAP;
    let above = top - SIZE_LABEL_GAP - SIZE_LABEL_HEIGHT;
    if below + SIZE_LABEL_HEIGHT <= controls_top {
        below
    } else if above >= SIZE_LABEL_GAP {
        above
    } else {
        (bottom.min(controls_top) - SIZE_LABEL_GAP - SIZE_LABEL_HEIGHT).max(top + SIZE_LABEL_GAP)
    }
}
