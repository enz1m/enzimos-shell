//! Working examples of the window materials and the Shell's animation styles.
use super::{Message as AppMessage, SettingsApp, settings_row};
use enzimos_shell::{
    control_layout::row_height,
    control_tile::{self, Info, ValueControl},
    desktop_preferences::{OptionKey, WallpaperKind},
    i18n::tr,
    motion,
    notifications::{card, motion::Timing},
    reveal::{Attachment, PanelShadow, Reveal},
    settings::{Change, QuickAction},
    shell_style::ShellStyle,
};
use enzui_core::{collect::SemanticsNode, semantics::Role};
use enzui_theme::{EnzTheme, MaterialInk, MaterialStyle, WindowFrame, window_frame};
use enzui_widgets::{
    button::{ButtonKind, ButtonSize, enz_button},
    enz_icon, enz_text,
    image::{EnzImageFit, enz_image_handle},
    inert::Inert,
    motion::SlideDirection,
    rounded_clip::rounded_clip,
    surface::{SurfaceTone, enz_surface},
    title_bar::enz_title_bar,
    view_switcher::{SwitcherPage, enz_view_switcher},
};
use iced::{
    Alignment, Element, Event, Length, Rectangle, Size, Task, Vector,
    advanced::{
        Layout, Renderer as _, Shell, Widget, layout, mouse, renderer,
        widget::{Id, Operation, Tree, operation::Focusable, tree},
    },
    widget::{Space, column, container, pin, responsive, row, stack},
};
use std::time::{Duration, Instant};

/// How much slower the slow replay runs.
const SLOW: u16 = 4;
const BAR: f32 = 28.0;
const STYLES: [u8; 4] = [0, 1, 2, 3];

/// Where the example is in its one round.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Moment {
    /// The panel is open; nothing moves until the example plays again.
    #[default]
    Rest,
    Closed,
    Notified,
    Dismissed,
}

#[derive(Debug, Default)]
pub(super) struct State {
    run: u64,
    moment: Moment,
    /// The style of the round that plays.
    playing: u8,
    slow: bool,
    /// The choices the pointer is on.
    style: Option<u8>,
    frame: Option<WindowFrame>,
}

#[derive(Clone, Debug)]
pub(super) enum Message {
    /// Plays a style, or the chosen one.
    Play(Option<u8>, bool),
    /// The pointer went to a style, or left them.
    Style(Option<u8>),
    ChooseStyle(u8),
    Frame(Option<WindowFrame>),
    ChooseFrame(WindowFrame),
    Next(u64, Moment),
}

fn message(message: Message) -> AppMessage {
    AppMessage::Example(message)
}

fn frame_label(frame: WindowFrame) -> &'static str {
    match frame.name() {
        "opaque" => tr("shell-window-frame-opaque"),
        "frosted" => tr("shell-window-frame-frosted"),
        "flat_frosted" => tr("shell-window-frame-flat-frosted"),
        "subtle" => tr("shell-window-frame-subtle"),
        "glass" => tr("shell-window-frame-glass"),
        "clear" => tr("shell-window-frame-clear"),
        _ => tr("shell-window-frame-app"),
    }
}

fn explain_frame(frame: WindowFrame) -> &'static str {
    match frame.name() {
        "app" => tr("shell-window-frame-app-detail"),
        "opaque" => tr("shell-window-frame-opaque-detail"),
        "frosted" => tr("shell-window-frame-frosted-detail"),
        "flat_frosted" => tr("shell-window-frame-flat-frosted-detail"),
        "subtle" => tr("shell-window-frame-subtle-detail"),
        _ => "",
    }
}

fn explain_style(style: u8) -> &'static str {
    match style {
        1 => tr("shell-spring-detail"),
        2 => tr("shell-glide-detail"),
        3 => tr("shell-bloom-detail"),
        _ => tr("shell-standard-detail"),
    }
}

/// The frame of an app that asks for glass by itself, as Photos does.
fn glass_app(frame: WindowFrame) -> Option<MaterialStyle> {
    frame.resolve(WindowFrame::from_name("flat_frosted").and_then(|own| own.resolve(None)))
}

fn shell_tone(theme: &EnzTheme) -> iced::Color {
    iced::Color {
        a: 1.0,
        ..theme.palette.background
    }
}

/// A small app window whose frame is `material`, over whatever is beneath it.
fn window<'a>(
    theme: &EnzTheme,
    material: Option<MaterialStyle>,
    title: &'static str,
    content: Element<'a, AppMessage>,
    height: Length,
) -> Element<'a, AppMessage> {
    let radius = enzui_theme::text_defaults::window_radius();
    let fill = shell_tone(theme);
    let bar = enz_title_bar()
        .title(title)
        .height(38.0)
        .draggable(false)
        .tone(SurfaceTone::Transparent)
        .show_minimize(false)
        .show_maximize(false, false)
        .show_close(true)
        .on_gesture(|_| AppMessage::Noop)
        .into_element();
    let pane = container(content)
        .width(Length::Fill)
        .height(height)
        .padding([6, 8])
        .style(move |_| container::Style {
            background: Some(fill.into()),
            border: iced::Border::default().rounded((radius - 2.0).max(0.0)),
            ..Default::default()
        });
    // The frame keeps the app's own look on glass, as a real window's does.
    let body = iced::widget::themer(
        Some(theme.iced_theme()),
        column![
            bar,
            container(pane).padding(iced::Padding::from([0, 8]).bottom(8.0))
        ],
    );
    let mut frame = enz_surface(Element::from(body))
        .radius(radius)
        .elevation(2)
        .clip(true)
        .width(Length::Fill)
        .height(height);
    if let Some(style) = material {
        let mut tokens = window_frame::frame_tokens(style);
        if theme.palette.is_dark() {
            tokens = window_frame::in_dark(tokens);
        }
        frame = frame
            .material(style)
            .material_tokens(tokens)
            .material_ink(MaterialInk::Strong)
            .fill(fill);
    } else {
        frame = frame.fill(fill);
    }
    Inert::new(frame.into_element(), true).into()
}

fn album<'a>(
    icon: &'static str,
    name: &'static str,
    count: &'static str,
    theme: &EnzTheme,
) -> Element<'a, AppMessage> {
    row![
        enz_icon(icon)
            .size(18.0)
            .tint(theme.palette.accent)
            .into_element(),
        enz_text(name)
            .size_px(13.0)
            .single_line_elided()
            .width(Length::Fill)
            .into_element(),
        enz_text(count)
            .size_px(12.0)
            .muted_on(theme.palette.background)
            .no_wrap()
            .into_element(),
    ]
    .spacing(8)
    .padding([0, 4])
    .height(28)
    .align_y(Alignment::Center)
    .into()
}

/// The window that stands in for the person's own: Photos with its albums.
fn photos<'a>(theme: &EnzTheme, frame: WindowFrame) -> Element<'a, AppMessage> {
    let content = column![
        album("image", tr("shell-example-holiday"), "128", theme),
        album("flower-2", tr("shell-example-garden"), "64", theme),
        album("users", tr("shell-example-family"), "212", theme),
        row![
            Space::new().width(Length::Fill),
            enz_button(tr("shell-share-picker-share"), AppMessage::Noop)
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .into_element(),
            enz_button(tr("shell-open"), AppMessage::Noop)
                .kind(ButtonKind::Primary)
                .size(ButtonSize::Sm)
                .into_element(),
        ]
        .spacing(8)
        .padding(iced::Padding::from([4, 0]).bottom(2.0)),
    ]
    .width(Length::Fill);
    window(
        theme,
        glass_app(frame),
        tr("shell-photos"),
        content.into(),
        Length::Fill,
    )
}

/// One event of the example calendar: its left edge as a share of the day,
/// its top and height, name and colour.
type Appointment = (f32, f32, f32, &'static str, u32);

const DAY: [Appointment; 5] = [
    (0.0, 0.0, 74.0, "shell-example-market", 0x2f6fed),
    (0.34, 0.0, 82.0, "shell-example-lunch", 0xe8761a),
    (0.68, 0.0, 62.0, "shell-example-choir", 0x1f9d63),
    (0.0, 82.0, 200.0, "shell-example-dentist", 0xd63b72),
    (0.68, 70.0, 200.0, "shell-example-swimming", 0x8a4fd8),
];

/// A calendar window for the glass to sit over.
fn calendar<'a>(theme: &EnzTheme, frame: WindowFrame, size: Size) -> Element<'a, AppMessage> {
    // The window's own margins and title bar.
    let day = Size::new(size.width - 32.0, size.height - 58.0);
    let mut events = stack![Space::new().width(day.width).height(day.height)];
    for (left, top, height, name, color) in DAY {
        let color = enzimos_shell::theme_palette::rgb(color);
        let event = container(
            enz_text(tr(name))
                .size_px(11.5)
                .weight_rung(enzui_theme::WeightRung::Semibold)
                .color(iced::Color::WHITE)
                .single_line_elided()
                .into_element(),
        )
        .padding([4, 7])
        .width(day.width * 0.32)
        .height(height.min(day.height - top).max(0.0))
        .style(move |_| container::Style {
            background: Some(color.into()),
            border: iced::Border::default().rounded(7),
            ..Default::default()
        });
        events = events.push(pin(event).x(day.width * left).y(top));
    }
    // Calendar asks for no glass by itself.
    container(window(
        theme,
        frame.resolve(None),
        tr("shell-calendar"),
        events.into(),
        Length::Fill,
    ))
    .width(size.width)
    .height(size.height)
    .into()
}

fn sample(action: QuickAction, icon: &'static str, title: &'static str, detail: &str) -> Info {
    Info {
        action,
        icon,
        title,
        detail: detail.to_owned(),
        active: true,
        toggle: Some(true),
        enabled: true,
        primary_enabled: true,
        disclosure: false,
        opens: false,
        medium: String::new(),
        extra: String::new(),
        named: false,
        brief: Vec::new(),
        tip: String::new(),
        aria_label: None,
    }
}

const PANEL: Size = Size::new(262.0, 132.0);
const TOAST: f32 = 262.0;

/// Control Center in small, from its own tiles.
fn controls<'a>(theme: &EnzTheme) -> Element<'a, AppMessage> {
    let tile = |info: Info| {
        container(control_tile::view(
            info,
            enzimos_shell::control_layout::Shape::Pill,
            theme.clone(),
            AppMessage::Noop,
            None,
            None,
            false,
            (PANEL.width - 38.0) / 2.0,
            row_height(13.0),
            13.0,
            false,
            iced::Padding::ZERO,
        ))
        .height(row_height(13.0))
    };
    let volume = control_tile::view(
        sample(QuickAction::Volume, "volume-2", tr("shell-volume"), ""),
        enzimos_shell::control_layout::Shape::Wide,
        theme.clone(),
        AppMessage::Noop,
        None,
        Some(ValueControl {
            value: 60,
            minimum: 0,
            change: Box::new(|_| AppMessage::Noop),
        }),
        false,
        PANEL.width - 24.0,
        46.0,
        13.0,
        false,
        iced::Padding::ZERO,
    );
    container(
        column![
            row![
                tile(sample(
                    QuickAction::Network,
                    "wifi",
                    tr("shell-wi-fi"),
                    tr("shell-preview-network-name")
                )),
                tile(sample(
                    QuickAction::Bluetooth,
                    "bluetooth",
                    tr("shell-bluetooth"),
                    tr("shell-on")
                )),
            ]
            .spacing(8),
            container(volume).height(46),
        ]
        .spacing(8),
    )
    .padding(15)
    .width(PANEL.width)
    .height(PANEL.height)
    .into()
}

impl SettingsApp {
    pub(super) fn example_message(&mut self, event: Message) -> Task<AppMessage> {
        match event {
            Message::Style(style) => {
                self.example.style = style;
                match style {
                    // Every style is the same where nothing moves.
                    Some(style) if !self.still() => self.play(style, false),
                    _ => Task::none(),
                }
            }
            Message::ChooseStyle(style) => {
                self.example.style = None;
                let shown = self.example.moment != Moment::Rest
                    && self.example.playing == style
                    && !self.example.slow;
                let change = self.update(AppMessage::Change(Change::Compositor(
                    OptionKey::AnimationStyle,
                    i32::from(style),
                )));
                if shown {
                    return change;
                }
                Task::batch([change, self.play(style, false)])
            }
            Message::Frame(frame) => {
                self.example.frame = frame;
                Task::none()
            }
            Message::ChooseFrame(frame) => {
                self.example.frame = None;
                self.update(AppMessage::Theme(
                    super::theme_settings::Action::WindowFrame(frame),
                ))
            }
            Message::Play(style, slow) => self.play(
                style.unwrap_or(self.settings.compositor.animation_style),
                slow,
            ),
            Message::Next(run, moment) if run == self.example.run => {
                self.example.moment = moment;
                self.next_moment()
            }
            Message::Next(..) => Task::none(),
        }
    }

    /// Whether the person asked for no movement.
    fn still(&self) -> bool {
        self.tokens().motion.reduced_motion
    }

    fn play(&mut self, style: u8, slow: bool) -> Task<AppMessage> {
        self.example.run += 1;
        self.example.playing = style;
        self.example.slow = slow;
        self.example.moment = Moment::Closed;
        self.next_moment()
    }

    /// The desktop's animation speed, slowed down for the slow replay.
    fn example_rate(&self) -> f32 {
        let rate = f32::from(self.settings.compositor.animation_rate.clamp(25, 200));
        if self.example.slow {
            rate / f32::from(SLOW)
        } else {
            rate
        }
    }

    fn next_moment(&self) -> Task<AppMessage> {
        let factor = 100.0 / self.example_rate();
        let (moves, holds, next) = match self.example.moment {
            Moment::Rest => return Task::none(),
            Moment::Closed => (260.0, 60.0, Moment::Notified),
            Moment::Notified => (500.0, 900.0, Moment::Dismissed),
            Moment::Dismissed => (260.0, 60.0, Moment::Rest),
        };
        let run = self.example.run;
        let wait = Duration::from_secs_f32((moves * factor + holds) / 1000.0);
        Task::perform(async move { tokio::time::sleep(wait).await }, move |()| {
            message(Message::Next(run, next))
        })
    }

    fn picture(&self, height: Length) -> Element<'_, AppMessage> {
        use super::wallpaper_settings::preview::PreviewVisual;
        let visual = self.wallpaper.displayed(&self.settings.wallpaper);
        match visual {
            PreviewVisual::Image(path) => match self.wallpaper.handle(&path) {
                Some(handle) => enz_image_handle(handle)
                    .fit(EnzImageFit::Cover)
                    .width(Length::Fill)
                    .height(height)
                    .into_element(),
                None => fill(self.tokens().palette.surface_alt, height),
            },
            PreviewVisual::Color(color) if self.settings.wallpaper.kind == WallpaperKind::Color => {
                fill(color, height)
            }
            PreviewVisual::Color(_) => fill(self.tokens().palette.surface_alt, height),
        }
    }

    /// The top right of the desktop at its real size, with the person's own
    /// wallpaper, moving the Shell's own panel.
    fn desktop(&self, size: Size) -> Element<'_, AppMessage> {
        let State {
            moment,
            playing: style,
            ..
        } = self.example;
        let mut theme = self.tokens();
        let slow = 100.0 / self.example_rate();
        theme.motion.normal_ms *= slow;
        let palette = theme.palette.clone();
        let islands = self.settings.shell_style == ShellStyle::Islands;
        let level = self.settings.panel_shadow.min(3);
        let radius = 20.0;
        let attachment = if islands {
            Attachment::Island {
                center: PANEL.width - 28.0,
                seed_width: 76.0,
            }
        } else {
            Attachment::Bar
        };
        let reveal = Reveal::popup(
            false,
            attachment,
            radius,
            palette.surface,
            PanelShadow { room: true, level },
        );
        // On the joined bar the panel's shoulders and corners reach beyond its body.
        let shoulder = if islands { 0.0 } else { radius };
        let mut margins = reveal.margins();
        margins.left += shoulder;
        margins.right += shoulder;
        margins.bottom += shoulder;
        let panel = enzimos_shell::presentation::attached_fitted(
            container(controls(&theme)).padding(margins).into(),
            moment == Moment::Rest,
            SlideDirection::Up,
            &theme.iced_theme(),
            None,
            reveal,
            None,
            None,
            None,
            motion::expressive(style),
        );
        let edge = 10.0;
        let top = if islands { 8.0 + BAR } else { BAR + 4.0 };
        let panel = pin(container(panel)
            .width(PANEL.width + margins.left + margins.right)
            .height(PANEL.height + margins.top + margins.bottom))
        .x(size.width - margins.right - PANEL.width - margins.left)
        .y(top);
        let lit = !palette.is_dark();
        let toast = card::view(
            card::Card {
                style: self.settings.notifications.style,
                surface: card::Surface {
                    tint: palette.surface,
                    shadow: enzimos_shell::reveal::glass_shadow(
                        level,
                        if lit {
                            iced::Color::WHITE
                        } else {
                            iced::Color::BLACK
                        },
                        false,
                    ),
                    glass: false,
                },
                text: 13.0,
                radius: 18.0,
                icon: "calendar",
                app_icon: None,
                source: tr("shell-calendar"),
                time: Some(tr("shell-now").into()),
                summary: tr("shell-example-swimming"),
                body: tr("shell-example-starts-soon"),
                body_lines: 2,
                critical: false,
                image: None,
                dismiss: None,
                actions: Vec::new(),
                height: None,
                progress: None,
            },
            &palette,
        );
        let app = (size.width > 620.0).then(|| {
            pin(container(photos(&theme, theme.window_frame))
                .width(330)
                .height(172))
            .x(28)
            .y(top + 14.0)
        });
        let toast = pin(self.passing(
            container(toast).width(TOAST).into(),
            style,
            moment == Moment::Notified,
            TOAST,
        ))
        .x(size.width - edge - TOAST)
        .y(top + 10.0);
        let scene = stack![
            self.picture(Length::Fixed(size.height)),
            app,
            self.bar(&theme, islands),
            toast,
            panel,
        ]
        .width(size.width)
        .height(size.height);
        let scene = iced::widget::themer(Some(theme.iced_theme()), scene);
        Element::new(Shown(rounded_clip(scene, 12.0).into()))
    }

    fn passing<'a>(
        &self,
        child: Element<'a, AppMessage>,
        style: u8,
        shown: bool,
        width: f32,
    ) -> Element<'a, AppMessage> {
        let mut timing = Timing::new(100, self.still()).with_style(style, 100);
        let factor = 100.0 / self.example_rate();
        timing.slide = timing.slide.mul_f32(factor);
        timing.leave = timing.leave.mul_f32(factor);
        Element::new(Passing {
            child,
            shown,
            timing,
            travel: width + 2.0 * card::SHADOW_MARGIN,
        })
    }

    fn bar(&self, theme: &EnzTheme, islands: bool) -> Element<'_, AppMessage> {
        let palette = &theme.palette;
        let surface = palette.surface;
        let icon = |name: &'static str| enz_icon(name).size(15.0).into_element();
        let word = |text: &'static str| {
            enz_text(text)
                .size_px(12.5)
                .weight_rung(enzui_theme::WeightRung::Semibold)
                .no_wrap()
                .into_element()
        };
        let island = move |content: iced::widget::Row<'static, AppMessage>| {
            container(content.align_y(Alignment::Center))
                .height(BAR)
                .padding([0, 12])
                .align_y(Alignment::Center)
                .style(move |_| container::Style {
                    background: Some(surface.into()),
                    border: iced::Border::default().rounded(BAR / 2.0),
                    ..Default::default()
                })
        };
        let content = row![
            island(row![word(tr("shell-apps"))]),
            Space::new().width(Length::Fill),
            island(row![word("9:41")]),
            island(row![icon("wifi"), icon("volume-2"), icon("sliders-horizontal")].spacing(10)),
        ]
        .spacing(6);
        if islands {
            container(content)
                .padding(iced::Padding::from([0, 10]).top(8.0))
                .width(Length::Fill)
                .into()
        } else {
            container(content)
                .padding([2, 4])
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(surface.into()),
                    ..Default::default()
                })
                .into()
        }
    }

    fn play_buttons(&self) -> Element<'_, AppMessage> {
        let button = |label: &'static str, slow: bool| {
            enz_button(label, message(Message::Play(None, slow)))
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .id(format!("example-play-{slow}").into())
                .enabled(self.controls_live())
        };
        row![]
            .push(
                (!self.still())
                    .then(|| button(tr("shell-example-slow-motion"), true).into_element()),
            )
            .push(
                button(tr("shell-key-play"), false)
                    .icon("play")
                    .into_element(),
            )
            .spacing(8)
            .into()
    }

    /// The choices of an example, which it follows before one is taken.
    fn example_choice<'a>(
        &'a self,
        key: &'static str,
        labels: Vec<&'static str>,
        selected: usize,
        choose: impl Fn(usize) -> Message + 'a,
        near: impl Fn(Option<usize>) -> Message + 'a,
        focused: Option<Message>,
    ) -> Element<'a, AppMessage> {
        let title = enzimos_shell::settings_catalog::find(key)
            .expect("Registered setting")
            .title();
        let pages = labels
            .iter()
            .enumerate()
            .map(|(index, label)| SwitcherPage::new(index.to_string(), *label))
            .collect();
        let choices = enz_view_switcher(pages, selected, move |index| message(choose(index)))
            .stretch(true)
            .enabled(self.controls_live())
            .tab_id_prefix(self.scoped(format!("choice-{key}")))
            .aria_label(title)
            .into_element();
        Element::new(Approach {
            child: choices,
            near: Box::new(move |index| message(near(index))),
            focused: focused.map(message),
        })
    }

    /// An example with its choices below, and what the shown one is like.
    fn example_block<'a>(
        &self,
        example: Option<impl Into<Element<'a, AppMessage>>>,
        choice: Element<'a, AppMessage>,
        detail: &'static str,
    ) -> Element<'a, AppMessage> {
        let detail = enz_text(detail)
            .muted_on(self.tokens().palette.surface)
            .wrap(true)
            .align(enzui_widgets::text::TextAlign::Center)
            .into_element();
        container(
            column![]
                .push(example.map(Into::into))
                .push(choice)
                .push(detail)
                .spacing(10)
                .align_x(Alignment::Center),
        )
        .padding(iced::Padding::from([4, 10]).bottom(10.0))
        .into()
    }

    pub(super) fn motion_choice(&self) -> Element<'_, AppMessage> {
        let key = "windows/animation_style";
        let chosen = self.settings.compositor.animation_style.min(3);
        let still = self.still();
        let mut title = settings_row(tr("shell-shell-animation-style"))
            .icon("film")
            .subtitle(tr("shell-animation-style-detail"))
            .subtitle_wrap(true);
        if !self.in_popup() {
            title = title.control(self.play_buttons());
        }
        let choice = self.example_choice(
            key,
            STYLES.map(motion::style_label).to_vec(),
            usize::from(chosen),
            |index| Message::ChooseStyle(index as u8),
            |index| Message::Style(index.map(|index| index as u8)),
            (!still).then_some(Message::Play(None, false)),
        );
        let detail = if still {
            tr("shell-example-still")
        } else {
            explain_style(self.example.style.unwrap_or(chosen))
        };
        let example = self.page_only(|| {
            responsive(|size| self.desktop(Size::new(size.width, 250.0))).height(250)
        });
        self.anchor_setting(
            key,
            column![
                title.into_element(),
                self.example_block(example, choice, detail)
            ],
        )
    }

    pub(super) fn material_choice(&self) -> Element<'_, AppMessage> {
        let key = "appearance/window_frame";
        let current = self.tokens().window_frame;
        // Clear refracting glass (no blur) leaves window content unreadable
        // over other windows: it is only listed where a theme file chose it.
        let mut frames = ["app", "opaque", "frosted", "flat_frosted", "subtle"]
            .into_iter()
            .filter_map(WindowFrame::from_name)
            .collect::<Vec<_>>();
        let selected = frames
            .iter()
            .position(|frame| *frame == current)
            .unwrap_or_else(|| {
                frames.push(current);
                frames.len() - 1
            });
        let shown = self.example.frame.unwrap_or(current);
        let labels = frames.iter().map(|frame| frame_label(*frame)).collect();
        let near = frames.clone();
        let choice = self.example_choice(
            key,
            labels,
            selected,
            move |index| Message::ChooseFrame(frames[index]),
            move |index| Message::Frame(index.map(|index| near[index])),
            None,
        );
        let example = self.page_only(|| {
            responsive(move |size| self.material_scene(shown, Size::new(size.width, 272.0)))
                .height(272)
        });
        self.anchor_setting(
            key,
            column![
                settings_row(tr("shell-window-frame"))
                    .icon("blend")
                    .subtitle(tr("shell-window-frame-detail"))
                    .subtitle_wrap(true)
                    .into_element(),
                self.example_block(example, choice, explain_frame(shown))
            ],
        )
    }

    /// One example window over the wallpaper and a window behind it.
    fn material_scene(&self, frame: WindowFrame, size: Size) -> Element<'_, AppMessage> {
        let theme = self.tokens();
        let back = Size::new(size.width * 0.66, size.height * 0.76);
        let front = Size::new(size.width * 0.72, 172.0);
        let edge = 36.0;
        let scene = stack![
            self.picture(Length::Fixed(size.height)),
            pin(calendar(&theme, frame, back)).x(edge).y(14),
            pin(container(photos(&theme, frame))
                .width(front.width)
                .height(front.height))
            .x(size.width - front.width - edge)
            .y(size.height - front.height - 8.0),
        ]
        .width(size.width)
        .height(size.height);
        rounded_clip(scene, 12.0).into()
    }
}

fn fill<'a>(color: iced::Color, height: Length) -> Element<'a, AppMessage> {
    container(Space::new())
        .width(Length::Fill)
        .height(height)
        .style(move |_| container::Style {
            background: Some(color.into()),
            ..Default::default()
        })
        .into()
}

/// Slides its child in from the right and out again with a toast's timing,
/// asking for frames only while it moves.
struct Passing<'a> {
    child: Element<'a, AppMessage>,
    shown: bool,
    timing: Timing,
    travel: f32,
}

struct Passage {
    shown: bool,
    started: Option<Instant>,
    due: bool,
    offset: f32,
}

impl Passing<'_> {
    fn span(&self) -> Duration {
        if self.shown {
            self.timing.slide
        } else {
            self.timing.leave
        }
    }
    fn rest(&self) -> f32 {
        if self.shown { 0.0 } else { self.travel }
    }
}

impl Widget<AppMessage, iced::Theme, iced::Renderer> for Passing<'_> {
    fn size(&self) -> Size<Length> {
        self.child.as_widget().size()
    }
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Passage>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Passage {
            shown: self.shown,
            started: None,
            due: false,
            offset: self.rest(),
        })
    }
    fn diff(&mut self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<Passage>();
        if state.shown != self.shown {
            state.shown = self.shown;
            state.started = None;
            state.due = !self.timing.reduced;
            if self.timing.reduced {
                state.offset = self.rest();
            }
        }
        tree.diff_children(std::slice::from_mut(&mut self.child));
    }
    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) {
        self.child
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        tree.size = tree.children[0].size;
    }
    fn frame_interest(&self, tree: &Tree) -> bool {
        tree.state.downcast_ref::<Passage>().due
            || tree.children.iter().any(Tree::has_frame_interest)
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        shell: &mut Shell<'_, AppMessage>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<Passage>();
        if let Event::Window(iced::window::Event::RedrawRequested(at)) = event
            && state.due
        {
            let elapsed = at.saturating_duration_since(*state.started.get_or_insert(*at));
            state.due = elapsed < self.span();
            state.offset = if self.shown {
                self.travel * (1.0 - self.timing.entrance(elapsed, false).1)
            } else {
                self.travel * self.timing.exit(elapsed)
            };
            shell.request_redraw();
        }
        let resting = !state.due && state.shown;
        if resting || matches!(event, Event::Window(_)) {
            let inner = layout.child(&tree.children, 0);
            self.child.as_widget_mut().update(
                &mut tree.children[0],
                event,
                inner,
                cursor,
                renderer,
                shell,
                viewport,
            );
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let offset = tree.state.downcast_ref::<Passage>().offset;
        if offset >= self.travel {
            return;
        }
        let shift = Vector::new(offset, 0.0);
        renderer.with_translation(shift, |renderer| {
            self.child.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout.child(&tree.children, 0),
                cursor,
                &(*viewport - shift),
            );
        });
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let inner = layout.child(&tree.children, 0);
        self.child.as_widget_mut().operate(
            &mut tree.children[0],
            inner,
            viewport,
            renderer,
            operation,
        );
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.child.as_widget().mouse_interaction(
            &tree.children[0],
            layout.child(&tree.children, 0),
            cursor,
            viewport,
            renderer,
        )
    }
}

/// An example that only shows: it takes no input, and unlike [`Inert`] still
/// moves when a parent delivers its frames as ordinary events.
struct Shown<'a>(Element<'a, AppMessage>);

impl Widget<AppMessage, iced::Theme, iced::Renderer> for Shown<'_> {
    fn size(&self) -> Size<Length> {
        self.0.as_widget().size()
    }
    fn tag(&self) -> tree::Tag {
        self.0.as_widget().tag()
    }
    fn state(&self) -> tree::State {
        self.0.as_widget().state()
    }
    fn diff(&mut self, tree: &mut Tree) {
        self.0.as_widget_mut().diff(tree);
    }
    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) {
        self.0.as_widget_mut().layout(tree, renderer, limits);
    }
    fn frame_interest(&self, tree: &Tree) -> bool {
        self.0.as_widget().frame_interest(tree)
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout,
        _cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        shell: &mut Shell<'_, AppMessage>,
        viewport: &Rectangle,
    ) {
        if matches!(event, Event::Window(_)) {
            self.0.as_widget_mut().update(
                tree,
                event,
                layout,
                mouse::Cursor::Unavailable,
                renderer,
                shell,
                viewport,
            );
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.0.as_widget().draw(
            tree,
            renderer,
            theme,
            style,
            layout,
            mouse::Cursor::Unavailable,
            viewport,
        );
    }
}

/// Tells which choice of a segmented strip the pointer is on, and when the
/// strip gets the keyboard focus.
struct Approach<'a> {
    child: Element<'a, AppMessage>,
    near: Box<dyn Fn(Option<usize>) -> AppMessage + 'a>,
    focused: Option<AppMessage>,
}

#[derive(Default)]
struct Reached {
    near: Option<usize>,
    focused: bool,
}

/// Reads the strip's choices and its focus.
#[derive(Default)]
struct Survey {
    choices: Vec<Rectangle>,
    focused: bool,
}

impl Operation for Survey {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn focusable(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
        self.focused |= state.is_focused();
    }
    fn custom(&mut self, _id: Option<&Id>, bounds: Rectangle, state: &mut dyn std::any::Any) {
        if state
            .downcast_ref::<SemanticsNode>()
            .is_some_and(|node| node.semantics.role == Role::Tab)
        {
            self.choices.push(bounds);
        }
    }
}

impl Widget<AppMessage, iced::Theme, iced::Renderer> for Approach<'_> {
    fn size(&self) -> Size<Length> {
        self.child.as_widget().size()
    }
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Reached>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Reached::default())
    }
    fn diff(&mut self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_mut(&mut self.child));
    }
    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) {
        self.child
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        tree.size = tree.children[0].size;
    }
    fn frame_interest(&self, tree: &Tree) -> bool {
        tree.children.iter().any(Tree::has_frame_interest)
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        shell: &mut Shell<'_, AppMessage>,
        viewport: &Rectangle,
    ) {
        let inner = layout.child(&tree.children, 0);
        self.child.as_widget_mut().update(
            &mut tree.children[0],
            event,
            inner,
            cursor,
            renderer,
            shell,
            viewport,
        );
        if !matches!(event, Event::Mouse(_) | Event::Keyboard(_)) {
            return;
        }
        let over = cursor.position_over(layout.bounds());
        let state = tree.state.downcast_ref::<Reached>();
        if matches!(event, Event::Mouse(mouse::Event::CursorMoved { .. }))
            && over.is_none()
            && state.near.is_none()
        {
            return;
        }
        let mut survey = Survey::default();
        let inner = layout.child(&tree.children, 0);
        self.child.as_widget_mut().operate(
            &mut tree.children[0],
            inner,
            viewport,
            renderer,
            &mut survey,
        );
        let state = tree.state.downcast_mut::<Reached>();
        let near = over.and_then(|at| survey.choices.iter().position(|choice| choice.contains(at)));
        if near != state.near {
            state.near = near;
            shell.publish((self.near)(near));
        }
        // A click focuses the strip as well, and already chooses.
        let gained = survey.focused && !state.focused && matches!(event, Event::Keyboard(_));
        state.focused = survey.focused;
        if gained && let Some(message) = &self.focused {
            shell.publish(message.clone());
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.child.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout.child(&tree.children, 0),
            cursor,
            viewport,
        );
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let inner = layout.child(&tree.children, 0);
        self.child.as_widget_mut().operate(
            &mut tree.children[0],
            inner,
            viewport,
            renderer,
            operation,
        );
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.child.as_widget().mouse_interaction(
            &tree.children[0],
            layout.child(&tree.children, 0),
            cursor,
            viewport,
            renderer,
        )
    }
}
