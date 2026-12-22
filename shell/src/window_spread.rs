mod close;
mod drag;
mod outline;
mod pages;

use super::{Message, Shell, window_settings};
use close::{CloseState, caption_line};
use enzimos_shell::dock::{Geometry as DockGeometry, Position as DockPosition};
use enzimos_shell::i18n::tr;
use enzimos_shell::search::compositor::SpreadWindow;
use enzimos_shell::spread_layout::{self, Rect};
use enzui_core::semantics::{Role, Semantics};
use enzui_widgets::{
    clickable::enz_clickable,
    focus_button::focus_button,
    icon::enz_icon,
    text::{enz_text, line_box_px},
};
use iced::keyboard::{Key, Modifiers, key::Named};
use iced::widget::{column, container, image, mouse_area, pin, stack};
use iced::{Element, Length, Padding, Subscription, Task, window};
use std::{
    cell::Cell,
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[path = "spread_motion.rs"]
mod motion;

const DURATION: f32 = 0.26;
const MARGIN: f32 = 32.0;
const GAP: f32 = 28.0;
const CAPTION_TEXT: f32 = 13.0;
const CAPTION_GAP: f32 = 8.0;
const CAPTION_PADDING_Y: f32 = 5.0;
const RING: f32 = 6.0;
const CLOSE_SIZE: f32 = 32.0;
const WINDOW_KEYS: [&str; 10] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"];
const STRIP_GAP: f32 = 8.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Phase {
    #[default]
    Idle,
    Loading,
    Opening,
    Open,
    Closing,
}

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    window: SpreadWindow,
    from: Rect,
    to: Rect,
    picture: Option<image::Handle>,
    shortcut: Option<&'static str>,
}

#[derive(Clone, Debug)]
pub(crate) struct Loaded {
    output: String,
    desktop: i64,
    rounding: f32,
    entries: Vec<Entry>,
    pages: BTreeMap<i64, Vec<Entry>>,
}

/// Where the spread goes, known before its pictures are.
#[derive(Clone, Debug)]
pub(crate) struct Placed {
    desktop: enzimos_shell::search::compositor::SpreadDesktop,
    insets: Padding,
    strip: Option<Rect>,
    overview: bool,
}

/// Space occupied by Search's resting card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OverviewBand {
    pub search_height: f32,
}

#[derive(Clone, Copy, Debug)]
struct MotionFrames {
    first: Instant,
    latest: Instant,
}

#[derive(Debug)]
struct SwipeSettle {
    from: f32,
    to: f32,
    velocity: f32,
    slope: f32,
    duration: f32,
}

impl SwipeSettle {
    fn new(from: f32, to: f32, velocity: f32, duration: f32) -> Self {
        let mut settle = Self {
            from,
            to,
            velocity,
            slope: 0.0,
            duration: 0.0,
        };
        settle.set_duration(duration);
        settle
    }

    fn set_duration(&mut self, duration: f32) {
        let distance = self.to - self.from;
        self.duration = if distance.abs() < 0.001 {
            0.0
        } else {
            duration * (0.55 + 0.45 * distance.abs())
        };
        self.slope = if self.duration > 0.0 {
            (self.velocity * self.duration / distance).clamp(0.0, 3.0)
        } else {
            0.0
        };
    }

    fn position(&self, elapsed: f32) -> f32 {
        let t = if self.duration > 0.0 {
            (elapsed / self.duration).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let fraction = (ease_in_out(t) + self.slope * t * (1.0 - t).powi(2)).clamp(0.0, 1.0);
        self.from + (self.to - self.from) * fraction
    }
}

#[derive(Debug, Default)]
pub(crate) struct Spread {
    output: Option<String>,
    phase: Phase,
    generation: u64,
    load_task: Option<iced::task::Handle>,
    window: Option<window::Id>,
    desktop: i64,
    rounding: f32,
    area: [f32; 4],
    entries: Vec<Entry>,
    pages: BTreeMap<i64, Vec<Entry>>,
    position: Option<pages::Position>,
    native_desktop: Option<i64>,
    floating_outline: outline::Outline,
    tiled_outline: outline::Outline,
    selected: Option<u64>,
    hovered: Option<u64>,
    insets: Padding,
    close: CloseState,
    chosen: Option<usize>,
    started: Option<Instant>,
    frames: Cell<Option<MotionFrames>>,
    hiding: bool,
    hidden: bool,
    swipe: Cell<Option<f32>>,
    settle: Option<SwipeSettle>,
    closing_from: f32,
    duration: f32,
    // The window to focus once the overlay has closed: closing hands focus
    // on, so focusing earlier would be undone.
    focus_after: Option<(window::Id, u64)>,
    allocations: Vec<image::Allocation>,
    mapped: bool,
    after_search: bool,
    ready: bool,
    ready_frames: u8,
    // The overview's desktops strip, overlay-local; Search keeps the keyboard.
    strip: Option<Rect>,
    following: bool,
    drops: Drops,
}

#[derive(Debug, Default)]
struct Drops {
    moving: Option<(u64, u64)>,
    placements: Vec<Placement>,
    preview_allocations: Vec<image::Allocation>,
    retries: u8,
}

#[derive(Debug)]
struct Placement {
    source: u32,
    destination: u32,
    remaining: Option<Vec<Tile>>,
    tile: Tile,
    closed: bool,
}

#[derive(Debug)]
struct Tile {
    id: u64,
    rect: Rect,
    picture: Option<image::Handle>,
}

impl From<&Entry> for Tile {
    fn from(entry: &Entry) -> Self {
        Self {
            id: entry.window.stable_id,
            rect: entry.from,
            picture: entry.picture.clone(),
        }
    }
}

impl Drops {
    // A cached desktop is one flattened image. Replay the moves over it in order,
    // replacing it with wallpaper and surviving windows at the last departure.
    fn preview<'a>(
        &'a self,
        desktop: u32,
        cached: Option<&'a enzimos_shell::previews::Preview>,
    ) -> (Option<&'a image::Handle>, Vec<&'a Tile>) {
        let mut base = cached.map(|p| &p.image);
        let mut tiles = Vec::new();
        for placement in &self.placements {
            if placement.source == desktop
                && let Some(remaining) = &placement.remaining
            {
                base = cached.map(|p| &p.background);
                tiles.clear();
                tiles.extend(remaining);
            }
            if placement.destination == desktop && !placement.closed {
                tiles.push(&placement.tile);
            }
        }
        (base, tiles)
    }
}

#[derive(Clone, Debug)]
pub(crate) enum SpreadMessage {
    Toggle,
    Overview(OverviewBand),
    Desktop(u32),
    Position(i64, i64, i32),
    Placed(u64, Result<Placed, String>),
    SearchDrawn,
    Loaded(u64, Result<Loaded, String>),
    Allocated(u64, Vec<image::Allocation>),
    Presented(window::Id),
    Hidden(u64, Result<(), String>),
    MotionFinished(window::Id, Instant),
    Hover(u64),
    Leave(u64),
    Select(u64),
    Pick(u64),
    Close(u64),
    Move(u64, u32),
    Moved(u64, u64, Result<(), String>),
    CloseRequested(u64, u64, Result<(), String>),
    LiveWindows(u64, Result<std::collections::HashSet<u64>, String>),
    Dismiss,
    Key(Named),
    Restored(u64, Result<(), String>),
    Focused(Result<(), String>),
}

fn assign_window_keys(entries: &mut [Entry]) {
    entries.iter_mut().for_each(|entry| entry.shortcut = None);
    let mut by_age: Vec<_> = (0..entries.len()).collect();
    by_age.sort_unstable_by_key(|&index| entries[index].window.stable_id);
    for (index, key) in by_age.into_iter().zip(WINDOW_KEYS) {
        entries[index].shortcut = Some(key);
    }
}

fn spread_navigation_key(key: &Key) -> bool {
    matches!(
        key,
        Key::Named(
            Named::ArrowLeft | Named::ArrowRight | Named::ArrowUp | Named::ArrowDown | Named::Enter
        )
    )
}

pub(crate) fn activities_key_candidate(key: &Key) -> bool {
    spread_navigation_key(key)
        || matches!(key, Key::Named(Named::Delete))
        || matches!(key, Key::Character(text) if matches!(text.as_bytes(), [b'0'..=b'9']))
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Spread {
    fn outline(&self, entry: &Entry) -> outline::Outline {
        if entry.window.floating {
            self.floating_outline
        } else {
            self.tiled_outline
        }
    }

    pub(crate) fn owns(&self, id: window::Id) -> bool {
        self.window == Some(id)
    }

    pub(crate) fn closes(&self, id: window::Id) -> bool {
        self.owns(id)
            || self
                .focus_after
                .as_ref()
                .is_some_and(|(closed, _)| *closed == id)
    }

    fn active(&self) -> bool {
        self.phase != Phase::Idle
    }

    pub(crate) fn begin_swipe(&mut self) -> Option<f32> {
        if !matches!(self.phase, Phase::Loading | Phase::Opening | Phase::Open) {
            return None;
        }
        let at = self.sampled_at(Instant::now());
        let from = self.progress(at);
        self.freeze_reflow(at);
        self.swipe.set(Some(from));
        self.settle = None;
        self.started = None;
        self.frames.set(None);
        if self.phase == Phase::Open {
            self.phase = Phase::Opening;
        }
        Some(from)
    }

    pub(crate) fn reverse_swipe_close(&mut self) -> Option<f32> {
        if self.phase != Phase::Closing
            || self.settle.is_none()
            || (self.hidden && self.started.is_none())
        {
            return None;
        }
        self.phase = Phase::Opening;
        self.begin_swipe()
    }

    pub(crate) fn update_swipe(&self, progress: f32) {
        if self.swipe.get().is_some() {
            self.swipe.set(Some(progress));
        }
    }

    fn progress(&self, now: Instant) -> f32 {
        let elapsed = self.frames.get().map_or(0.0, |frames| {
            now.saturating_duration_since(frames.first).as_secs_f32()
        });
        if self.hidden {
            if let Some(progress) = self.swipe.get() {
                return progress;
            }
            if let Some(settle) = &self.settle {
                return settle.position(elapsed);
            }
        }
        let t = if self.duration <= 0.0 {
            1.0
        } else {
            elapsed / self.duration
        };
        match self.phase {
            Phase::Idle | Phase::Loading => 0.0,
            Phase::Opening => {
                if self.started.is_some() {
                    ease(t)
                } else {
                    0.0
                }
            }
            Phase::Open => 1.0,
            // A finished close keeps the windows' places until the overlay goes.
            Phase::Closing => {
                if self.started.is_some() {
                    self.closing_from * (1.0 - ease_in_out(t))
                } else {
                    0.0
                }
            }
        }
    }

    fn sampled_at(&self, now: Instant) -> Instant {
        self.frames.get().map_or(now, |frames| frames.latest)
    }

    fn motion_finished(&self, at: Instant) -> bool {
        self.frames.get().is_some_and(|frames| {
            let duration = self.settle.as_ref().map_or(self.duration, |s| s.duration);
            at >= frames.first && at.duration_since(frames.first).as_secs_f32() >= duration
        })
    }

    fn sample_frame(&self, at: Instant) -> bool {
        if self.started.is_none_or(|armed| at < armed) {
            return false;
        }
        let previous = self.frames.get();
        let finished = previous.is_some_and(|frames| self.motion_finished(frames.latest));
        self.frames.set(Some(MotionFrames {
            first: previous.map_or(at, |frames| frames.first),
            latest: at,
        }));
        !finished && self.motion_finished(at)
    }

    fn tracking_swipe(&self) -> bool {
        self.hidden && self.swipe.get().is_some()
    }

    fn animating(&self) -> bool {
        self.started.is_some()
            && !self
                .frames
                .get()
                .is_some_and(|frames| self.motion_finished(frames.latest))
    }
}

fn overview_bands(
    area: [f32; 4],
    insets: Padding,
    search: OverviewBand,
    bar_band: f32,
    bottom: bool,
) -> (Rect, Padding) {
    let height = (area[3] * 0.1).clamp(56.0, 104.0);
    let start = bar_band + search.search_height + STRIP_GAP;
    let y = if bottom {
        area[3] - start - height
    } else {
        start
    };
    let side = insets.left.max(insets.right) + MARGIN;
    let strip = Rect::new(side, y, (area[2] - 2.0 * side).max(1.0), height);
    let clear = start + height;
    let insets = if bottom {
        insets.bottom(insets.bottom.max(clear))
    } else {
        insets.top(insets.top.max(clear))
    };
    (strip, insets)
}

fn arrange(windows: &[SpreadWindow], area: [f32; 4], insets: Padding) -> Vec<(Rect, Rect)> {
    let from: Vec<Rect> = windows
        .iter()
        .map(|w| Rect::new(w.at[0] - area[0], w.at[1] - area[1], w.size[0], w.size[1]))
        .collect();
    let to = spread_places(&from, area, insets);
    from.into_iter().zip(to).collect()
}

fn spread_places(from: &[Rect], area: [f32; 4], insets: Padding) -> Vec<Rect> {
    let room = Rect::new(
        insets.left + MARGIN,
        insets.top + MARGIN,
        (area[2] - insets.x() - 2.0 * MARGIN).max(1.0),
        (area[3] - insets.y() - 2.0 * MARGIN).max(1.0),
    );
    spread_layout::layout(from, room, GAP, caption_height() + CAPTION_GAP)
}

fn caption_height() -> f32 {
    let text = enzui_theme::text_scale::effective().apply_px(CAPTION_TEXT);
    (line_box_px(text).max(20.0) + 2.0 * CAPTION_PADDING_Y).max(CLOSE_SIZE)
}

// Capture at the resting tile size to limit uploads.
fn picture_pixels(to: Rect, scale: f32) -> (u32, u32) {
    let scale = if scale.is_finite() {
        scale.clamp(1.0, 4.0)
    } else {
        1.0
    };
    let pixels = |logical: f32| ((logical * scale).ceil() as u32).clamp(1, 8192);
    (pixels(to.width), pixels(to.height))
}

async fn place(
    compositor: enzimos_shell::compositor::Compositor,
    metrics: enzimos_shell::settings::Metrics,
    bar: enzimos_shell::settings::BarEdge,
    overview: Option<OverviewBand>,
    dock: Option<(DockPosition, DockGeometry)>,
) -> Result<Placed, String> {
    let desktop = compositor.spread_windows(overview.is_some()).await?;
    // The overview opens on an empty desktop too, for Search and the desktops.
    if desktop.windows.is_empty() && overview.is_none() {
        return Err(tr("shell-no-windows-to-spread").into());
    }
    let area = desktop.output;
    let band = f32::from(metrics.bar_band());
    if area[3] < band + 1.0 {
        return Err(tr("shell-invalid-spread-geometry").into());
    }
    let (top, bottom) = if bar == enzimos_shell::settings::BarEdge::Top {
        (band, 0.0)
    } else {
        (0.0, band)
    };
    let mut insets = Padding::ZERO.top(top).bottom(bottom);
    if let Some((position, dock)) = dock.filter(|(_, dock)| dock.output_id == desktop.output_id) {
        let body = dock.body;
        insets = match position {
            DockPosition::Left => insets.left(body.x + body.width),
            DockPosition::Right => insets.right(area[2] - body.x),
            DockPosition::Top => insets.top(top.max(body.y + body.height)),
            DockPosition::Bottom => insets.bottom(bottom.max(area[3] - body.y)),
            DockPosition::Bar => insets,
        };
    }
    let (strip, insets) = match overview {
        Some(search) => {
            let (strip, bands) = overview_bands(
                area,
                insets,
                search,
                band,
                bar == enzimos_shell::settings::BarEdge::Bottom,
            );
            (Some(strip), bands)
        }
        None => (None, insets),
    };
    compositor
        .prepare_spread(&desktop, overview.is_some())
        .await?;
    Ok(Placed {
        desktop,
        insets,
        strip,
        overview: overview.is_some(),
    })
}

async fn load(
    root: std::path::PathBuf,
    compositor: enzimos_shell::compositor::Compositor,
    placed: Placed,
) -> Result<Loaded, String> {
    let Placed {
        mut desktop,
        insets,
        overview,
        ..
    } = placed;
    let area = desktop.output;
    let places = arrange(&desktop.windows, area, insets);
    let icons = tokio::task::spawn_blocking({
        let (output, scale) = (desktop.output_name.clone(), desktop.scale);
        let classes: Vec<_> = desktop
            .windows
            .iter()
            .chain(desktop.pages.values().flatten())
            .map(|window| window.class.clone())
            .collect();
        move || {
            enzimos_shell::app_icons::set_scale(&output, scale);
            enzimos_shell::app_icons::read_windows(classes.iter().map(String::as_str));
        }
    });
    let pages = pages::prepare(
        root.clone(),
        std::mem::take(&mut desktop.pages),
        area,
        insets,
        desktop.scale,
    );
    let capture = iced::futures::future::join_all(desktop.windows.iter().zip(&places).map(
        |(window, (_, to))| {
            let (w, h) = picture_pixels(*to, desktop.scale);
            enzimos_shell::previews::capture_window(
                root.clone(),
                window.address.clone(),
                window.title_bar,
                w,
                h,
            )
        },
    ));
    let ((rounding, _), pictures, pages, _) =
        iced::futures::join!(compositor.window_rounding(), capture, pages, icons);
    let mut entries: Vec<_> = desktop
        .windows
        .into_iter()
        .zip(places)
        .zip(pictures)
        .map(|((window, (from, to)), picture)| Entry {
            window,
            from,
            to,
            picture: picture.ok(),
            shortcut: None,
        })
        .collect();
    if overview {
        assign_window_keys(&mut entries);
    }
    Ok(Loaded {
        output: desktop.output_name,
        desktop: desktop.desktop,
        rounding,
        entries,
        pages,
    })
}

fn tile_picture<'a>(
    entry: &'a Entry,
    r: Rect,
    radius: f32,
    palette: &enzui_theme::Palette,
) -> Element<'a, Message> {
    let surface = palette.surface;
    let text = palette.text;
    match &entry.picture {
        // On the surface colour: a window whose frame the compositor
        // paints (glass) leaves that frame clear in its picture.
        Some(handle) => container(
            image(handle.clone())
                .width(r.width)
                .height(r.height)
                .content_fit(iced::ContentFit::Fill)
                .border_radius(radius),
        )
        .width(r.width)
        .height(r.height)
        .style(move |_| container::Style {
            background: Some(surface.into()),
            border: iced::Border {
                radius: radius.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into(),
        None => {
            let (name, icon) = enzimos_shell::search::catalogue::app_identity(&entry.window.class);
            container(
                column![
                    match icon {
                        Some(path) =>
                            enzimos_shell::app_icons::icon(&path, 48.0).into_element(48.0),
                        None => enz_icon("app-window").size(32.0).into_element(),
                    },
                    enz_text(name.unwrap_or_else(|| entry.window.class.clone()))
                        .size_px(enzui_theme::text_scale::effective().apply_px(13.0))
                        .single_line_elided()
                        .into_element()
                ]
                .spacing(8)
                .align_x(iced::Alignment::Center),
            )
            .center(Length::Fill)
            .width(r.width)
            .height(r.height)
            .style(move |_| container::Style {
                background: Some(surface.into()),
                border: iced::Border {
                    radius: radius.into(),
                    ..Default::default()
                },
                text_color: Some(text),
                ..Default::default()
            })
            .into()
        }
    }
}

fn tile_label(entry: &Entry) -> String {
    if entry.window.title.is_empty() {
        enzimos_shell::search::catalogue::app_identity(&entry.window.class)
            .0
            .unwrap_or_else(|| entry.window.class.clone())
    } else {
        entry.window.title.clone()
    }
}

fn framed_picture<'a>(
    entry: &'a Entry,
    r: Rect,
    spread: &Spread,
    selected: bool,
    palette: &enzui_theme::Palette,
) -> Element<'a, Message> {
    let radius = spread.rounding.min(r.width.min(r.height) * 0.5);
    stack![
        container(tile_picture(entry, r, radius, palette))
            .padding(RING)
            .width(r.width + 2.0 * RING)
            .height(r.height + 2.0 * RING),
        spread.outline(entry).layer(selected, radius, RING),
    ]
    .into()
}

fn picture_button<'a>(
    picture: Element<'a, Message>,
    entry: &Entry,
    label: &str,
    overview: bool,
) -> Element<'a, Message> {
    let id = entry.window.stable_id;
    let activate = Message::Spread(SpreadMessage::Pick(id));
    if overview {
        let name = entry.shortcut.map_or_else(
            || label.to_owned(),
            |key| {
                enzimos_shell::tr!(
                    "shell-overview-window-shortcut",
                    "title" => enzimos_shell::i18n::argument(&label),
                    "key" => key
                )
            },
        );
        focus_button(picture, activate)
            .semantics(Semantics::new(Role::Button).label(name))
            .id(drag::window_widget(id))
            .style_focus(|_, _| Default::default())
            .into()
    } else {
        mouse_area(picture)
            .on_press(activate)
            .interaction(iced::mouse::Interaction::Pointer)
            .into()
    }
}

fn tile_caption<'a>(
    entry: &Entry,
    label: String,
    selected: bool,
    overview: bool,
    show_close: bool,
    palette: &enzui_theme::Palette,
) -> Element<'a, Message> {
    let icon = match enzimos_shell::search::catalogue::app_identity(&entry.window.class).1 {
        Some(path) => enzimos_shell::app_icons::icon(&path, 18.0).into_element(18.0),
        None => enz_icon("app-window").size(16.0).into_element(),
    };
    let chip_fill = if selected {
        palette.accent_soft
    } else {
        palette.surface_elevated
    };
    let title = enz_text(label.clone())
        .size_px(enzui_theme::text_scale::effective().apply_px(CAPTION_TEXT))
        .weight_rung(if selected {
            enzui_theme::WeightRung::Semibold
        } else {
            enzui_theme::WeightRung::Medium
        })
        .single_line_elided()
        .into_element();
    let mut caption = iced::widget::row![icon, title]
        .spacing(6)
        .align_y(iced::Alignment::Center);
    if let Some(shortcut) = entry.shortcut {
        let accent = palette.accent;
        let badge = container(
            enz_text(shortcut)
                .size_px(12.0)
                .weight_rung(enzui_theme::WeightRung::Semibold)
                .color(palette.on_accent())
                .into_element(),
        )
        .center(Length::Fixed(20.0))
        .style(move |_| container::Style {
            background: Some(accent.into()),
            border: iced::Border {
                radius: 10.0.into(),
                ..Default::default()
            },
            ..Default::default()
        });
        caption = caption.push(badge);
    }
    let text = palette.text;
    let chip = container(caption)
        .padding([CAPTION_PADDING_Y, 12.0])
        .width(Length::Shrink)
        .style(move |_| container::Style {
            background: Some(chip_fill.into()),
            border: iced::Border {
                radius: 999.0.into(),
                ..Default::default()
            },
            text_color: Some(text),
            ..Default::default()
        });
    if !overview {
        return chip.into();
    }

    let id = entry.window.stable_id;
    let mut controls = iced::widget::row![
        mouse_area(chip)
            .on_press(Message::Spread(SpreadMessage::Select(id)))
            .interaction(iced::mouse::Interaction::Pointer)
    ]
    .spacing(4)
    .align_y(iced::Alignment::Center);
    if show_close {
        let name = enzimos_shell::tr!(
            "shell-overview-close-window",
            "title" => enzimos_shell::i18n::argument(&label)
        );
        controls = controls.push(
            enz_clickable(
                enz_icon("action.close").size(16.0).into_element(),
                Message::Spread(SpreadMessage::Close(id)),
            )
            .aria_label(name)
            .radius(CLOSE_SIZE / 2.0)
            .width(CLOSE_SIZE)
            .height(CLOSE_SIZE)
            .tokens(enzui_widgets::clickable::ClickableTokens {
                background: palette.surface_elevated,
                ..enzui_widgets::clickable::ClickableTokens::from_palette(palette)
            })
            .into_element(),
        );
    } else {
        controls = controls.push(iced::widget::space().width(CLOSE_SIZE).height(CLOSE_SIZE));
    }
    controls.into()
}

/// A window's frames, as they are drawn.
fn drawn(id: window::Id) -> Subscription<window::Id> {
    iced::event::listen_raw(|event, _, window| match event {
        iced::Event::Window(window::Event::RedrawRequested(_)) => Some(window),
        _ => None,
    })
    .with(id)
    .filter_map(|(owner, window)| (owner == window).then_some(window))
}

impl Shell {
    pub(crate) fn spread_message(&mut self, message: SpreadMessage) -> Task<Message> {
        let generation = self.spread.generation;
        match message {
            SpreadMessage::Toggle => match self.spread.phase {
                // Hide tiled windows with opacity to preserve their layout during the spread.
                Phase::Idle => self.load_spread(None),
                Phase::Loading => self.end_spread(),
                _ => self.close_spread(None),
            },
            SpreadMessage::Overview(band) if self.spread.phase == Phase::Idle => {
                self.load_spread(Some(band))
            }
            SpreadMessage::Overview(_) => Task::none(),
            SpreadMessage::Desktop(id)
                if self.desktops.as_ref().is_some_and(|d| d.active == id) =>
            {
                Task::none()
            }
            SpreadMessage::Desktop(id) => self.overview_select_desktop(id),
            SpreadMessage::Position(active, other, offset) => {
                if self.activities && self.spread.duration > 0.0 {
                    self.spread.track_position(active, other, offset);
                } else {
                    self.spread.position = None;
                }
                self.redraw_only = self.spread.window;
                Task::none()
            }
            SpreadMessage::Placed(sent, result)
                if sent == generation && self.spread.phase == Phase::Loading =>
            {
                match result {
                    Ok(placed) => {
                        self.spread.desktop = placed.desktop.desktop;
                        self.spread.area = placed.desktop.output;
                        self.spread.insets = placed.insets;
                        self.spread.strip = placed.strip;
                        // Opening the window blocks drawing, so Search's first frame goes first.
                        self.spread.after_search = self.search.showing && !self.search.started;
                        let open = if self.spread.after_search {
                            Task::none()
                        } else {
                            self.open_spread_window()
                        };
                        Task::batch([self.load_spread_pictures(placed), open])
                    }
                    Err(error) => self.spread_failed(&error),
                }
            }
            SpreadMessage::Placed(..) => Task::none(),
            SpreadMessage::SearchDrawn => {
                if self.search.started && self.spread.after_search {
                    self.open_spread_window()
                } else {
                    self.quiet = true;
                    Task::none()
                }
            }
            SpreadMessage::Loaded(sent, result)
                if sent == generation && self.spread.phase == Phase::Loading =>
            {
                self.spread.load_task = None;
                match result {
                    Ok(loaded) => {
                        self.spread.output = Some(loaded.output);
                        self.spread.desktop = loaded.desktop;
                        self.spread.rounding = loaded.rounding;
                        self.spread.entries = loaded.entries;
                        self.spread.pages = loaded.pages;
                        self.spread_loaded()
                    }
                    Err(error) => self.spread_failed(&error),
                }
            }
            SpreadMessage::Allocated(sent, allocations)
                if sent == generation && self.spread.phase == Phase::Opening =>
            {
                // A picture that cannot be uploaded still loads on its own.
                self.spread.allocations = allocations;
                self.spread.ready = true;
                self.spread_ready_frames()
            }
            SpreadMessage::Allocated(..) => Task::none(),
            SpreadMessage::Loaded(..) => Task::none(),
            SpreadMessage::Presented(id) => self.spread_presented(id),
            SpreadMessage::Hidden(sent, Err(error)) if sent == generation => {
                eprintln!("enzimos-shell spread: {error}");
                if self.spread.phase == Phase::Closing && self.spread.settle.is_some() {
                    self.end_spread()
                } else {
                    self.close_spread(None)
                }
            }
            SpreadMessage::Hidden(sent, Ok(())) if sent == generation => {
                self.spread.hidden = true;
                // Start motion after hiding the original windows so the compositor's work does
                // not skip opening frames.
                if self.spread.swipe.get().is_none()
                    && self.spread.started.is_none()
                    && (self.spread.phase == Phase::Opening
                        || (self.spread.phase == Phase::Closing && self.spread.settle.is_some()))
                {
                    self.spread.started = Some(Instant::now());
                    self.spread.frames.set(None);
                }
                self.redraw_only = self.spread.window;
                Task::none()
            }
            SpreadMessage::Hidden(..) => Task::none(),
            SpreadMessage::MotionFinished(id, at)
                if self.spread.owns(id) && self.spread.motion_finished(at) =>
            {
                self.redraw_only = Some(id);
                match self.spread.phase {
                    Phase::Opening => {
                        self.spread.started = None;
                        self.spread.settle = None;
                        self.spread.phase = Phase::Open;
                        self.spread.following = false;
                        if self.activities {
                            self.redraw_only = None;
                        }
                        Task::batch([
                            self.refresh_overview_search(),
                            self.check_spread_windows_if_dirty(),
                        ])
                    }
                    Phase::Open if self.spread.is_reflowing() => {
                        self.spread.finish_reflow_frame(at);
                        Task::none()
                    }
                    Phase::Closing => {
                        self.spread.started = None;
                        let chosen = self
                            .spread
                            .chosen
                            .and_then(|index| self.spread.entries.get(index))
                            .map(|entry| entry.window.stable_id);
                        let compositor = self.compositor.clone();
                        Task::perform(
                            async move { compositor.spread_restore(chosen).await },
                            move |result| {
                                Message::Spread(SpreadMessage::Restored(generation, result))
                            },
                        )
                    }
                    _ => Task::none(),
                }
            }
            SpreadMessage::MotionFinished(..) => {
                self.quiet = true;
                Task::none()
            }
            SpreadMessage::Hover(id)
                if self.spread.phase == Phase::Open && !self.spread.is_reflowing() =>
            {
                self.spread.hovered = Some(id);
                if self.spread.strip.is_none() {
                    self.spread.selected = Some(id);
                }
                self.redraw_only = self.spread.window;
                Task::none()
            }
            SpreadMessage::Leave(id) if self.spread.hovered == Some(id) => {
                self.spread.hovered = None;
                self.redraw_only = self.spread.window;
                Task::none()
            }
            SpreadMessage::Select(id) if self.spread.live_index(id).is_some() => {
                self.spread.selected = Some(id);
                self.redraw_only = self.spread.window;
                Task::none()
            }
            SpreadMessage::Hover(_) | SpreadMessage::Leave(_) | SpreadMessage::Select(_) => {
                self.quiet = true;
                Task::none()
            }
            SpreadMessage::Pick(id) => self
                .spread
                .live_index(id)
                .map_or_else(Task::none, |index| self.close_spread(Some(index))),
            SpreadMessage::Close(id) => self.request_spread_close(id),
            SpreadMessage::Move(id, destination)
                if self.activities
                    && self.spread.phase == Phase::Open
                    && !self.spread.is_reflowing()
                    && self.spread.drops.moving.is_none()
                    && !self.spread.close.pending.contains(&id)
                    && let Some(index) = self.spread.live_index(id)
                    && self.desktops.as_ref().is_some_and(|desktops| {
                        i64::from(desktops.active) == self.spread.desktop
                            && destination != desktops.active
                            && desktops
                                .entries
                                .iter()
                                .any(|desktop| desktop.id == destination)
                    }) =>
            {
                let remaining = self
                    .spread
                    .entries
                    .iter()
                    .filter(|entry| {
                        entry.window.stable_id != id
                            && !self.spread.close.removed.contains(&entry.window.stable_id)
                    })
                    .map(Tile::from)
                    .collect();
                self.spread.drops.placements.push(Placement {
                    source: self.spread.desktop as u32,
                    destination,
                    remaining: Some(remaining),
                    tile: Tile::from(&self.spread.entries[index]),
                    closed: false,
                });
                self.spread.drops.moving = Some((generation, id));
                self.spread.drops.retries = 0;
                self.invalidate_previews();
                let compositor = self.compositor.clone();
                let source = self.spread.desktop;
                Task::perform(
                    async move { compositor.spread_move(id, source, destination).await },
                    move |result| Message::Spread(SpreadMessage::Moved(generation, id, result)),
                )
            }
            SpreadMessage::Moved(sent, id, result)
                if self.spread.drops.moving == Some((sent, id)) =>
            {
                self.spread.drops.moving = None;
                if result.is_ok() {
                    self.spread.remember_move(id);
                }
                match result {
                    Err(error) => {
                        self.spread.drops.placements.pop();
                        self.notice = Some(error);
                    }
                    Ok(())
                        if self.spread.phase == Phase::Open
                            && self
                                .spread
                                .drops
                                .placements
                                .last()
                                .is_some_and(|p| i64::from(p.source) == self.spread.desktop) =>
                    {
                        if self.spread.close.removed.insert(id) {
                            let reduced =
                                self.window_tokens(self.spread.window).motion.reduced_motion;
                            self.spread.start_reflow(Instant::now(), reduced);
                        }
                    }
                    Ok(()) => {}
                }
                self.invalidate_previews();
                self.desktop_dirty = true;
                if self.desktop_busy {
                    Task::none()
                } else {
                    self.refresh_desktops(None)
                }
            }
            SpreadMessage::Move(..) | SpreadMessage::Moved(..) => Task::none(),
            SpreadMessage::CloseRequested(sent, id, result) if sent == generation => {
                self.spread_close_requested(id, result)
            }
            SpreadMessage::LiveWindows(sent, result) if sent == generation => {
                self.spread_windows_read(result)
            }
            SpreadMessage::CloseRequested(..) | SpreadMessage::LiveWindows(..) => Task::none(),
            SpreadMessage::Dismiss => self.close_spread(None),
            SpreadMessage::Key(key) => {
                self.redraw_only = self.spread.window;
                self.spread_key(key)
            }
            SpreadMessage::Restored(sent, result) if sent == generation => {
                if let Err(error) = result {
                    self.notice = Some(error);
                }
                self.end_spread()
            }
            SpreadMessage::Restored(..) => Task::none(),
            SpreadMessage::Focused(result) => {
                if let Err(error) = result {
                    self.notice = Some(error);
                }
                Task::none()
            }
        }
    }

    pub(crate) fn follow_overview_desktop(&mut self, band: OverviewBand) -> Task<Message> {
        let Some(desktops) = &self.desktops else {
            return Task::none();
        };
        let desktop = i64::from(desktops.active);
        if self.spread_desktop() == Some(desktop) {
            return Task::none();
        }
        if self.spread.phase == Phase::Open && self.spread.hidden {
            let empty = desktops
                .entries
                .iter()
                .any(|d| d.id == desktops.active && d.windows == 0);
            if self.spread.switch_page(desktop, empty) {
                self.redraw_only = None;
                return self.refresh_overview_search();
            }
        }
        self.spread = Spread {
            generation: self.spread.generation,
            window: self.spread.window,
            mapped: self.spread.mapped,
            area: self.spread.area,
            strip: self.spread.strip,
            output: self.spread.output.take(),
            following: self.spread.hidden || self.spread.following,
            drops: std::mem::take(&mut self.spread.drops),
            desktop,
            ..Spread::default()
        };
        self.load_spread(Some(band))
    }

    fn load_spread(&mut self, overview: Option<OverviewBand>) -> Task<Message> {
        self.spread.generation += 1;
        self.spread.phase = Phase::Loading;
        let generation = self.spread.generation;
        let (compositor, metrics, bar) = (self.overview_compositor(), self.metrics, self.bar);
        let dock = if overview.is_some() && self.dock_active() && self.dock.window.is_some() {
            self.dock
                .geometry
                .clone()
                .map(|geometry| (self.dock.preferences.position, geometry))
        } else {
            None
        };
        let (load, handle) = Task::perform(
            place(compositor, metrics, bar, overview, dock),
            move |result| Message::Spread(SpreadMessage::Placed(generation, result)),
        )
        .abortable();
        self.spread.load_task = Some(handle.abort_on_drop());
        load
    }

    fn load_spread_pictures(&mut self, placed: Placed) -> Task<Message> {
        let generation = self.spread.generation;
        let (load, handle) = Task::perform(
            load(self.root.clone(), self.overview_compositor(), placed),
            move |result| Message::Spread(SpreadMessage::Loaded(generation, result)),
        )
        .abortable();
        self.spread.load_task = Some(handle.abort_on_drop());
        load
    }

    fn spread_failed(&mut self, error: &str) -> Task<Message> {
        eprintln!("enzimos-shell spread: {error}");
        self.overview_spread_failed();
        Task::batch([self.end_spread(), self.refresh_overview_search()])
    }

    fn spread_loaded(&mut self) -> Task<Message> {
        let reduced = self.window_tokens(None).motion.reduced_motion;
        let p = &self.desired_settings.compositor;
        let accent = self.base_tokens().palette.accent;
        self.spread.floating_outline = outline::Outline::new(p, accent, true, reduced);
        self.spread.tiled_outline = outline::Outline::new(p, accent, false, reduced);
        self.spread.duration = if reduced || !self.desired_settings.compositor.animations {
            0.0
        } else {
            DURATION
                * enzimos_shell::motion::duration_factor(
                    self.desired_settings.compositor.animation_rate,
                )
        };
        if let Some(settle) = &mut self.spread.settle {
            settle.set_duration(self.spread.duration);
        }
        self.spread.selected = None;
        self.spread.ready = false;
        self.spread.phase = Phase::Opening;
        match self.spread.window {
            Some(id) if self.spread.mapped => self.upload_spread(id),
            Some(_) => Task::none(),
            None => self.open_spread_window(),
        }
    }

    fn open_spread_window(&mut self) -> Task<Message> {
        self.spread.after_search = false;
        if self.spread.window.is_some() {
            return Task::none();
        }
        let area = self.spread.area;
        let (id, open) = window::open(window_settings("dev.enzim.WindowSpread", area[2], area[3]));
        self.spread.window = Some(id);
        open.map(Message::Opened)
    }

    pub(crate) fn spread_opened(&mut self, id: window::Id) -> Task<Message> {
        if !self.spread.owns(id) {
            return Task::none();
        }
        self.spread.mapped = true;
        if self.spread.phase != Phase::Opening {
            return Task::none();
        }
        self.upload_spread(id)
    }

    fn upload_spread(&mut self, id: window::Id) -> Task<Message> {
        let generation = self.spread.generation;
        let uploads: Vec<_> = self
            .spread
            .entries
            .iter()
            .chain(self.spread.pages.values().flatten())
            .filter_map(|entry| entry.picture.clone())
            .chain(
                self.previews
                    .first()
                    .filter(|_| self.activities)
                    .map(|p| p.background.clone()),
            )
            .map(|picture| image::allocate_in(id, picture))
            .collect();
        // Empty batches have no upload completion to await.
        if uploads.is_empty() {
            return Task::done(Message::Spread(SpreadMessage::Allocated(
                generation,
                Vec::new(),
            )));
        }
        Task::batch(uploads).collect().map(move |results| {
            Message::Spread(SpreadMessage::Allocated(
                generation,
                results.into_iter().filter_map(Result::ok).collect(),
            ))
        })
    }

    // Leave one frame for the uploaded previews before hiding the originals.
    fn spread_ready_frames(&mut self) -> Task<Message> {
        let Some(id) = self.spread.window else {
            return Task::none();
        };
        self.spread.ready_frames = 2;
        self.redraw_only = Some(id);
        Task::none()
    }

    fn spread_presented(&mut self, id: window::Id) -> Task<Message> {
        if !self.spread.owns(id) || self.spread.ready_frames == 0 {
            self.quiet = true;
            return Task::none();
        }
        self.spread.ready_frames -= 1;
        self.redraw_only = Some(id);
        if self.spread.ready_frames != 0 {
            return Task::none();
        }
        self.begin_spread()
    }

    fn begin_spread(&mut self) -> Task<Message> {
        if self.spread.phase != Phase::Opening
            || self.spread.started.is_some()
            || std::mem::replace(&mut self.spread.hiding, true)
        {
            return Task::none();
        }
        let addresses: Vec<String> = self
            .spread
            .entries
            .iter()
            .chain(self.spread.pages.values().flatten())
            .map(|entry| entry.window.address.clone())
            .collect();
        let compositor = self.compositor.clone();
        let generation = self.spread.generation;
        let output = self
            .spread
            .output
            .clone()
            .filter(|_| self.spread.strip.is_some());
        Task::perform(
            async move { compositor.spread_hide(&addresses, output.as_deref()).await },
            move |result| Message::Spread(SpreadMessage::Hidden(generation, result)),
        )
    }

    pub(crate) fn settle_spread_swipe(
        &mut self,
        position: Option<f32>,
        open: bool,
        velocity: f32,
    ) -> Task<Message> {
        let Some(tracked) = self.spread.swipe.take() else {
            return Task::none();
        };
        if !open && !self.spread.hiding {
            return self.end_spread();
        }
        let from = position.unwrap_or(tracked);
        let to = if open { 1.0 } else { 0.0 };
        if self.spread.phase != Phase::Loading {
            self.spread.phase = if open { Phase::Opening } else { Phase::Closing };
        }
        self.spread.settle = Some(SwipeSettle::new(from, to, velocity, self.spread.duration));
        self.spread.frames.set(None);
        self.spread.started = self.spread.hidden.then(Instant::now);
        Task::none()
    }

    pub(crate) fn close_spread(&mut self, chosen: Option<usize>) -> Task<Message> {
        self.spread.position = None;
        let with_search = self.activities;
        let search = self.overview_spread_closing();
        let spread = match self.spread.phase {
            Phase::Opening if !self.spread.hiding => {
                self.spread.chosen = chosen.filter(|index| *index < self.spread.entries.len());
                self.end_spread()
            }
            Phase::Opening | Phase::Open => {
                let now = Instant::now();
                let sample = self.spread.sampled_at(now);
                self.spread.closing_from = self.spread.progress(sample);
                self.spread.swipe.set(None);
                self.spread.settle = None;
                self.spread.freeze_reflow(sample);
                self.spread.phase = Phase::Closing;
                self.spread.chosen = chosen.filter(|index| *index < self.spread.entries.len());
                self.spread.started = Some(now);
                self.spread.frames.set(None);
                if !with_search {
                    self.redraw_only = self.spread.window;
                }
                Task::none()
            }
            Phase::Loading => self.end_spread(),
            Phase::Idle | Phase::Closing => Task::none(),
        };
        Task::batch([search, spread])
    }

    fn end_spread(&mut self) -> Task<Message> {
        let window = self.spread.window.take();
        let chosen = self
            .spread
            .chosen
            .and_then(|index| self.spread.entries.get(index))
            .map(|entry| entry.window.stable_id);
        let focus_after = window.zip(chosen);
        self.spread = Spread {
            generation: self.spread.generation + 1,
            focus_after,
            ..Spread::default()
        };
        window.map_or_else(Task::none, window::close)
    }

    pub(crate) fn spread_closed(&mut self, id: window::Id) -> Task<Message> {
        if self.spread.owns(id) {
            return self.abort_spread();
        }
        let Some((_, stable_id)) = self.spread.focus_after.take_if(|(closed, _)| *closed == id)
        else {
            return Task::none();
        };
        let compositor = self.compositor.clone();
        Task::perform(
            async move { compositor.spread_restore(Some(stable_id)).await },
            |result| Message::Spread(SpreadMessage::Focused(result)),
        )
    }

    pub(crate) fn overview_compositor(&self) -> enzimos_shell::compositor::Compositor {
        let output = self.spread.output.as_deref().filter(|_| self.activities);
        self.compositor.on_workspace_output(output)
    }

    pub(crate) fn drop_in_flight(&self) -> bool {
        self.spread.drops.moving.is_some()
    }

    pub(crate) fn retry_drop_previews(&mut self) -> Task<Message> {
        let drops = &mut self.spread.drops;
        if !self.activities || drops.placements.is_empty() || drops.retries >= 3 {
            return Task::none();
        }
        let delay = Duration::from_millis(250 << drops.retries);
        drops.retries += 1;
        self.preview_dirty = true;
        self.preview_wait = self.preview_wait.wrapping_add(1);
        let wait = self.preview_wait;
        Task::perform(async move { tokio::time::sleep(delay).await }, move |()| {
            Message::PreviewsDue(wait)
        })
    }

    pub(crate) fn reconcile_placements(&mut self, allocations: Vec<image::Allocation>) {
        let drops = &mut self.spread.drops;
        drops.preview_allocations = allocations;
        if drops.moving.is_none() {
            drops.placements.retain_mut(|p| {
                // A fresh capture already reflects departures. Keep only the
                // destination fallback for windows skipped by the capture budget.
                p.remaining = None;
                !p.closed
                    && self.previews.iter().any(|preview| {
                        preview.desktop == p.destination && preview.missing.contains(&p.tile.id)
                    })
            });
        }
    }

    pub(crate) fn overview_preview_window(&self) -> Option<window::Id> {
        self.spread.window.filter(|_| self.activities)
    }

    pub(crate) fn spread_desktop(&self) -> Option<i64> {
        self.spread.window.is_some().then_some(self.spread.desktop)
    }

    pub(crate) fn abort_spread(&mut self) -> Task<Message> {
        let search = self.overview_spread_closing();
        let spread = if self.spread.active() {
            self.end_spread()
        } else {
            Task::none()
        };
        Task::batch([search, spread])
    }

    pub(crate) fn spread_active(&self) -> bool {
        self.spread.active()
    }

    pub(crate) fn activities_window_key(
        &self,
        key: &Key,
        modifiers: Modifiers,
    ) -> Option<SpreadMessage> {
        if !self.activities
            || self.spread.phase != Phase::Open
            || self.spread.entries.is_empty()
            || modifiers.intersects(Modifiers::CTRL | Modifiers::ALT | Modifiers::LOGO)
            || !self.search.accepts_overview_keys()
        {
            return None;
        }
        match key {
            Key::Character(digit) => self
                .spread
                .entries
                .iter()
                .find(|entry| {
                    entry.shortcut == Some(digit.as_str()) && !self.spread.entry_gone(entry)
                })
                .map(|entry| SpreadMessage::Pick(entry.window.stable_id)),
            Key::Named(Named::Delete) if modifiers.is_empty() => {
                self.spread.current_tile().map(SpreadMessage::Close)
            }
            Key::Named(named) if modifiers.is_empty() && spread_navigation_key(key) => {
                Some(SpreadMessage::Key(*named))
            }
            _ => None,
        }
    }

    fn spread_key(&mut self, key: Named) -> Task<Message> {
        if self.spread.phase != Phase::Open {
            return Task::none();
        }
        // The window that had focus is stacked last: the arrows start there,
        // and Enter with nothing chosen picks it.
        let Some(selected) = self
            .spread
            .current_tile()
            .and_then(|id| self.spread.live_index(id))
        else {
            return Task::none();
        };
        if matches!(key, Named::Enter | Named::Space) {
            return self.close_spread(Some(selected));
        }
        if key == Named::Delete {
            return self.request_spread_close(self.spread.entries[selected].window.stable_id);
        }
        let current = &self.spread.entries[selected];
        let center = |r: Rect| (r.x + r.width / 2.0, r.y + r.height / 2.0);
        let (cx, cy) = center(current.to);
        let best = self
            .spread
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| !self.spread.entry_gone(entry))
            .filter_map(|(index, entry)| {
                let (x, y) = center(entry.to);
                let (dx, dy) = (x - cx, y - cy);
                let ahead = match key {
                    Named::ArrowLeft => -dx,
                    Named::ArrowRight => dx,
                    Named::ArrowUp => -dy,
                    Named::ArrowDown => dy,
                    _ => return None,
                };
                let aside = if matches!(key, Named::ArrowLeft | Named::ArrowRight) {
                    dy.abs()
                } else {
                    dx.abs()
                };
                (ahead > 1.0).then_some((index, ahead + 2.0 * aside))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1));
        self.spread.selected = Some(
            self.spread.entries[best.map_or(selected, |(index, _)| index)]
                .window
                .stable_id,
        );
        Task::none()
    }

    pub(crate) fn spread_subscription(&self) -> Subscription<Message> {
        let Some(id) = self.spread.window else {
            return match self.search.window.filter(|_| self.spread.after_search) {
                Some(search) => drawn(search).map(|_| Message::Spread(SpreadMessage::SearchDrawn)),
                None => Subscription::none(),
            };
        };
        let keys = iced::event::listen_with_interest(
            iced::event::Interest::KEYBOARD,
            |event, status, window| match event {
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key: ref key @ Key::Named(named),
                    modifiers,
                    repeat,
                    ..
                }) if status == iced::event::Status::Ignored
                    && (spread_navigation_key(key)
                        || named == Named::Delete && modifiers.is_empty() && !repeat) =>
                {
                    Some((window, named))
                }
                _ => None,
            },
        )
        .with(id)
        .filter_map(|(owner, (window, key))| {
            (owner == window).then_some(Message::Spread(SpreadMessage::Key(key)))
        });
        let presented = if self.spread.ready_frames > 0 {
            drawn(id).map(|id| Message::Spread(SpreadMessage::Presented(id)))
        } else {
            Subscription::none()
        };
        Subscription::batch([keys, presented])
    }

    fn overview_strip(&self, strip: Rect, palette: &enzui_theme::Palette) -> Element<'_, Message> {
        let p = palette.clone();
        let aspect = (self.spread.area[2] / self.spread.area[3].max(1.0)).clamp(0.5, 4.0);
        let outline = self.spread.floating_outline;
        let radius = self.spread.rounding;
        let height = (strip.height - 2.0 * RING).max(1.0);
        let mut cards = iced::widget::row![]
            .spacing(14)
            .align_y(iced::Alignment::Center);
        if let Some(desktops) = &self.desktops {
            let count = desktops.entries.len();
            let width = (height * aspect)
                .min((strip.width + 14.0) / count as f32 - (14.0 + 2.0 * RING))
                .max(32.0);
            for (index, desktop) in desktops.entries.iter().enumerate() {
                let active = desktop.id == desktops.active;
                let cached = self
                    .previews
                    .iter()
                    .find(|preview| preview.desktop == desktop.id);
                let (preview, placements) = self.spread.drops.preview(desktop.id, cached);
                let spare = placements.is_empty()
                    && !active
                    && desktop.windows == 0
                    && index + 1 == count
                    && index > 0;
                let size = if spare {
                    iced::Size::new((width * 0.45).max(44.0), height)
                } else {
                    iced::Size::new(width, height)
                };
                let picture: Element<'_, Message> = if spare {
                    container(
                        enz_icon("plus")
                            .size(20.0)
                            .tint(p.text_muted)
                            .into_element(),
                    )
                    .center_x(size.width)
                    .center_y(size.height)
                    .style(move |_| container::Style {
                        background: Some(iced::Color { a: 0.08, ..p.text }.into()),
                        border: iced::Border {
                            radius: radius.into(),
                            width: 1.0,
                            color: iced::Color { a: 0.22, ..p.text },
                        },
                        ..Default::default()
                    })
                    .into()
                } else if let Some(preview) = preview {
                    enzui_widgets::image::enz_image_handle(preview.clone())
                        .fit(enzui_widgets::image::EnzImageFit::Cover)
                        .width(Length::Fixed(size.width))
                        .height(Length::Fixed(size.height))
                        .radius(radius)
                        .into_element()
                } else {
                    container(enz_icon("monitor").size(22.0).into_element())
                        .center_x(size.width)
                        .center_y(size.height)
                        .style(move |_| container::Style {
                            background: Some(p.surface_alt.into()),
                            border: iced::Border {
                                radius: radius.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        })
                        .into()
                };
                let picture = if !placements.is_empty() {
                    let sx = size.width / self.spread.area[2];
                    let sy = size.height / self.spread.area[3];
                    let mut layers = vec![picture];
                    for placement in placements {
                        let r = placement.rect;
                        let tile: Element<'_, Message> = if let Some(handle) = &placement.picture {
                            iced::widget::image(handle.clone())
                                .width(r.width * sx)
                                .height(r.height * sy)
                                .into()
                        } else {
                            container(enz_icon("monitor").size(14.0).into_element())
                                .center_x(r.width * sx)
                                .center_y(r.height * sy)
                                .into()
                        };
                        layers.push(pin(tile).x(r.x * sx).y(r.y * sy).into());
                    }
                    stack(layers)
                        .width(size.width)
                        .height(size.height)
                        .clip(true)
                        .into()
                } else {
                    picture
                };
                let mut tokens = enzui_widgets::clickable::ClickableTokens::from_palette(&p);
                tokens.background = iced::Color::TRANSPARENT;
                tokens.focus_ring_width = 0.0;
                let framed = stack![
                    container(picture)
                        .padding(RING)
                        .width(size.width + 2.0 * RING)
                        .height(size.height + 2.0 * RING),
                    outline.layer(
                        self.spread
                            .position
                            .map_or(active, |pos| pos.indicated() == i64::from(desktop.id)),
                        radius,
                        RING
                    )
                ];
                cards = cards.push(
                    enzui_widgets::clickable::enz_clickable(
                        framed,
                        Message::Spread(SpreadMessage::Desktop(desktop.id)),
                    )
                    .aria_label(enzimos_shell::tr!("workspace-caption", "number" => index + 1, "windows" => desktop.windows, "current" => if active { "yes" } else { "no" }))
                    .description(tr("shell-select-desktop"))
                    .id(drag::desktop_widget(desktop.id))
                    .tokens(tokens)
                    .width(size.width + 2.0*RING)
                    .height(size.height + 2.0*RING)
                    .padding(0)
                    .radius(radius + RING)
                    .into_element(),
                );
            }
        }
        container(cards)
            .center_x(strip.width)
            .height(strip.height)
            .into()
    }

    pub(crate) fn spread_view(&self, id: window::Id) -> Option<Element<'_, Message>> {
        if !self.spread.owns(id) {
            return None;
        }
        let tokens = self.window_tokens(Some(id));
        let palette = tokens.palette;
        let scrim = mouse_area(motion::backdrop(&self.spread))
            .on_press(Message::Spread(SpreadMessage::Dismiss));
        let mut layers: Vec<Element<'_, Message>> = vec![scrim.into()];
        if self.spread.following
            && let Some(rect) = self.spread.strip
        {
            layers.push(
                pin(self.overview_strip(rect, &palette))
                    .x(rect.x)
                    .y(rect.y)
                    .into(),
            );
        }
        if self.spread.ready {
            let strip = self
                .spread
                .strip
                .filter(|_| !self.spread.following)
                .map(|rect| (rect, self.overview_strip(rect, &palette)));
            if self.spread.phase == Phase::Open && !self.spread.is_reflowing() {
                if let Some((rect, strip)) = strip {
                    layers.push(pin(strip).x(rect.x).y(rect.y).into());
                }
                if let Some(position) = self.spread.position {
                    layers.push(self.sliding_pages(position, &palette));
                } else {
                    self.resting_tiles(&self.spread.entries, &palette, &mut layers);
                }
            } else {
                let direction = if self.bar == enzimos_shell::settings::BarEdge::Bottom {
                    1.0
                } else {
                    -1.0
                };
                layers.push(motion::tiles(
                    &self.spread,
                    id,
                    &palette,
                    strip,
                    12.0 * direction,
                ));
            }
        }
        let view = stack(layers)
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
        if self.spread.strip.is_none()
            || self.spread.phase != Phase::Open
            || self.spread.is_reflowing()
            || self.spread.position.is_some()
            || self.spread.drops.moving.is_some()
        {
            return Some(view);
        }
        let targets = self.desktops.iter().flat_map(|desktops| {
            desktops
                .entries
                .iter()
                .filter(|desktop| desktop.id != desktops.active)
                .map(|desktop| desktop.id)
        });
        Some(drag::overview_drag(
            view,
            self.spread
                .entries
                .iter()
                .filter(|entry| {
                    !self.spread.entry_gone(entry)
                        && !self.spread.close.pending.contains(&entry.window.stable_id)
                })
                .map(|entry| entry.window.stable_id),
            targets,
            palette.accent,
        ))
    }

    fn resting_tiles<'a>(
        &'a self,
        entries: &'a [Entry],
        palette: &enzui_theme::Palette,
        layers: &mut Vec<Element<'a, Message>>,
    ) {
        let overview = self.spread.strip.is_some();
        let close_tile = if self.spread.position.is_some() {
            entries.last().map(|e| e.window.stable_id)
        } else {
            self.spread.current_tile()
        };
        let footer = caption_height();
        for entry in entries {
            let r = entry.to;
            let id = entry.window.stable_id;
            let selected = self.spread.selected == Some(id) || self.spread.hovered == Some(id);
            let picture = framed_picture(entry, r, &self.spread, selected, palette);
            let label = tile_label(entry);
            let pick = picture_button(picture, entry, &label, overview);
            let chip = tile_caption(
                entry,
                label,
                selected,
                overview,
                selected || close_tile == Some(id),
                palette,
            );
            let hover = Message::Spread(SpreadMessage::Hover(id));
            let caption_y = caption_line(r, entries.iter().map(|other| other.to)) + CAPTION_GAP;
            if overview {
                let width = r.width + 2.0 * RING;
                let height = caption_y - r.y + RING + footer;
                let tile = stack![
                    iced::widget::space().width(width).height(height),
                    pick,
                    pin(container(chip).center_x(width)).y(caption_y - r.y + RING),
                ]
                .width(width)
                .height(height);
                layers.push(
                    pin(mouse_area(tile)
                        .on_enter(hover)
                        .on_exit(Message::Spread(SpreadMessage::Leave(id))))
                    .x(r.x - RING)
                    .y(r.y - RING)
                    .into(),
                );
            } else {
                layers.push(
                    pin(mouse_area(pick).on_enter(hover))
                        .x(r.x - RING)
                        .y(r.y - RING)
                        .into(),
                );
                layers.push(
                    pin(container(chip).center_x(r.width.max(120.0)))
                        .x(r.x + r.width / 2.0 - r.width.max(120.0) / 2.0)
                        .y(caption_y)
                        .into(),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use enzimos_shell::workspaces::Desktops;

    fn overview_with_window() -> Shell {
        let mut shell = crate::shell_tests::controls_shell();
        let id = window::Id::unique();
        shell.activities = true;
        shell.spread.window = Some(id);
        shell.spread.output = Some("TEST".into());
        shell.spread.desktop = 1;
        shell.spread.phase = Phase::Open;
        shell.spread.selected = Some(8);
        let desktops = Desktops::parse(r#"{"active":2,"desktops":[{"id":2,"windows":1,"placeholder":false},{"id":3,"windows":0,"placeholder":true}]}"#).unwrap();
        let _ = shell.update_chrome(Message::DesktopsRead(
            shell.desktop_generation,
            Ok(desktops),
        ));
        assert!(shell.activities && shell.spread.owns(id));
        assert_eq!(shell.spread.desktop, 2);
        assert_eq!(shell.spread.phase, Phase::Loading);
        assert_eq!(shell.spread.selected, None);

        let rect = Rect::new(30.0, 60.0, 400.0, 240.0);
        shell.spread.phase = Phase::Open;
        shell.spread.entries.push(Entry {
            window: SpreadWindow {
                title_bar: false,
                address: "0xa".into(),
                stable_id: 10,
                floating: true,
                pid: 42,
                title: String::new(),
                class: String::new(),
                at: [30.0, 60.0],
                size: [400.0, 240.0],
            },
            from: rect,
            to: rect,
            shortcut: Some("1"),
            picture: None,
        });
        shell.previews = vec![cached(2), cached(3)];
        shell
    }

    fn cached(desktop: u32) -> enzimos_shell::previews::Preview {
        enzimos_shell::previews::Preview {
            desktop,
            image: image::Handle::from_rgba(1, 1, vec![desktop as u8; 4]),
            background: image::Handle::from_rgba(1, 1, vec![1; 4]),
            unavailable: 0,
            missing: vec![],
        }
    }

    #[test]
    fn prepared_desktops_swap_without_opening_or_recapturing() {
        let mut shell = overview_with_window();
        shell.spread.hidden = true;
        shell.spread.ready = true;
        shell.spread.area = [0.0, 0.0, 1440.0, 900.0];
        let mut other = shell.spread.entries[0].clone();
        other.window.stable_id = 20;
        shell.spread.pages.insert(3, vec![other]);
        let generation = shell.spread.generation;
        switch(&mut shell);
        assert!(shell.spread.hidden && shell.spread.ready);
        assert_eq!(shell.spread.phase, Phase::Open);
        assert_eq!(shell.spread.generation, generation);
        assert_eq!(shell.spread.entries[0].window.stable_id, 20);
        assert_eq!(shell.spread.pages[&2][0].window.stable_id, 10);
        assert_eq!(shell.spread.native_desktop, Some(2));
        assert!(shell.spread.switch_page(2, false));
        assert_eq!(shell.spread.entries[0].window.stable_id, 10);
        assert!(shell.spread.switch_page(4, true));
        assert!(shell.spread.entries.is_empty());
    }

    fn switch(shell: &mut Shell) {
        let desktops = Desktops::parse(r#"{"active":3,"desktops":[{"id":2,"windows":1,"placeholder":false},{"id":3,"windows":1,"placeholder":false},{"id":4,"windows":0,"placeholder":true}]}"#).unwrap();
        let _ = shell.update_chrome(Message::DesktopsRead(
            shell.desktop_generation,
            Ok(desktops),
        ));
        assert_eq!(shell.spread.desktop, 3);
        assert_eq!(shell.spread.output.as_deref(), Some("TEST"));
    }

    fn assert_strip(shell: &Shell, remaining: &[u64], moved: bool) {
        let source = &shell.previews[0];
        let target = &shell.previews[1];
        let (base, tiles) = shell.spread.drops.preview(2, Some(source));
        assert!(std::ptr::eq(base.unwrap(), &source.background));
        assert_eq!(tiles.iter().map(|t| t.id).collect::<Vec<_>>(), remaining);
        let (base, tiles) = shell.spread.drops.preview(3, Some(target));
        assert!(std::ptr::eq(base.unwrap(), &target.image));
        assert_eq!(tiles.len(), usize::from(moved));
        if moved {
            assert_eq!(tiles[0].id, 10);
        }
    }

    #[test]
    fn drop_recomposes_source_across_switch_failure_and_close() {
        let mut shell = overview_with_window();
        let generation = shell.spread.generation;
        let mut other = shell.spread.entries[0].clone();
        other.window.stable_id = 11;
        other.picture = Some(image::Handle::from_rgba(1, 1, vec![9; 4]));
        shell.spread.entries.push(other);
        let _ = shell.spread_message(SpreadMessage::Move(10, 3));
        assert_strip(&shell, &[11], true);
        let _ = shell.spread_message(SpreadMessage::Moved(generation, 10, Ok(())));
        switch(&mut shell);
        assert_strip(&shell, &[11], true);
        for attempt in 1..=4 {
            shell.preview_dirty = false;
            let _ = shell.update_chrome(Message::PreviewsReady(
                shell.preview_generation,
                shell.preview_revision,
                Err("capture failed".into()),
                vec![],
            ));
            assert!(shell.preview_failed);
            assert_eq!(shell.preview_dirty, attempt <= 3);
            assert_strip(&shell, &[11], true);
        }
        shell.spread.phase = Phase::Open;
        let _ = shell.spread_message(SpreadMessage::LiveWindows(
            shell.spread.generation,
            Ok([11].into()),
        ));
        assert_strip(&shell, &[11], false);
    }

    #[test]
    fn move_reply_after_switch_only_affects_the_original_drop() {
        for accepted in [false, true] {
            let mut shell = overview_with_window();
            let generation = shell.spread.generation;
            let entry = shell.spread.entries[0].clone();
            let _ = shell.spread_message(SpreadMessage::Move(10, 3));
            assert_strip(&shell, &[], true);
            switch(&mut shell);
            assert_ne!(shell.spread.generation, generation);
            shell.spread.phase = Phase::Open;
            shell.spread.entries.push(entry);
            let _ = shell.update_chrome(Message::PreviewsReady(
                shell.preview_generation,
                shell.preview_revision,
                Ok(vec![]),
                vec![],
            ));
            assert_strip(&shell, &[], true);
            let result = if accepted {
                Ok(())
            } else {
                Err("rejected".into())
            };
            let _ = shell.spread_message(SpreadMessage::Moved(generation, 10, result));
            assert!(!shell.drop_in_flight());
            assert_eq!(shell.spread.live_index(10), Some(0));
            if accepted {
                assert_strip(&shell, &[], true);
            } else {
                let source = &shell.previews[0];
                let (base, tiles) = shell.spread.drops.preview(2, Some(source));
                assert!(std::ptr::eq(base.unwrap(), &source.image));
                assert!(tiles.is_empty());
                assert!(shell.spread.drops.preview(3, None).1.is_empty());
            }
        }
    }

    #[test]
    fn overview_follows_desktops_and_reconciles_drops() {
        let mut shell = overview_with_window();
        let generation = shell.spread.generation;
        let _ = shell.spread_message(SpreadMessage::Move(10, 3));
        assert_eq!(shell.spread.drops.placements[0].destination, 3);
        shell.reconcile_placements(Vec::new());
        assert_eq!(shell.spread.drops.placements.len(), 1);
        let _ = shell.spread_message(SpreadMessage::Moved(generation, 10, Err("rejected".into())));
        assert!(shell.spread.drops.placements.is_empty());
        assert_eq!(shell.spread.live_index(10), Some(0));

        let _ = shell.spread_message(SpreadMessage::Move(10, 3));
        let stale = shell.preview_revision;
        let _ = shell.spread_message(SpreadMessage::Moved(generation, 10, Ok(())));
        let _ = shell.update_chrome(Message::PreviewsReady(
            shell.preview_generation,
            stale,
            Ok(vec![]),
            vec![],
        ));
        assert_eq!(shell.spread.drops.placements.len(), 1);
        let mut preview = enzimos_shell::previews::Preview {
            desktop: 3,
            image: image::Handle::from_rgba(1, 1, vec![0; 4]),
            background: image::Handle::from_rgba(1, 1, vec![1; 4]),
            unavailable: 1,
            missing: vec![10],
        };
        let _ = shell.update_chrome(Message::PreviewsReady(
            shell.preview_generation,
            shell.preview_revision,
            Ok(vec![preview.clone()]),
            vec![],
        ));
        assert_eq!(shell.spread.drops.placements.len(), 1);
        switch(&mut shell);
        assert_eq!(shell.spread.drops.preview(3, None).1.len(), 1);
        preview.missing.clear();
        preview.unavailable = 0;
        let _ = shell.update_chrome(Message::PreviewsReady(
            shell.preview_generation,
            shell.preview_revision,
            Ok(vec![preview]),
            vec![],
        ));
        assert!(shell.spread.drops.placements.is_empty());
        assert!(!shell.quiet);
    }
}
