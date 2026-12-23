use super::{Message, Shell, window_settings};
use enzui_core::semantics::Live;
use enzimos_shell::commands::Command;
use enzimos_shell::search::compositor::{SwitchEntry, SwitcherSnapshot};
use enzimos_shell::tr;
use enzui_theme::text_scale::ui_px;
use enzui_widgets::{
    icon::enz_icon,
    listbox_shape::{listbox, listbox_option},
    semantics_container::SemanticsContainer,
    text::{TextAlign, TextSize, enz_text, line_box_px},
    text_measure::{MeasureTypography, enz_text_measure_width},
};
use iced::futures::{StreamExt, stream};
use iced::widget::{column, container, image, image::Handle, row, stack};
use iced::{Element, Length, Task, window};
use std::{collections::HashMap, time::Duration};

const SHADOW_ROOM: f32 = 24.0;
const PADDING: f32 = 16.0;
const SCREEN_MARGIN: f32 = 60.0;
const PICTURE: iced::Size = iced::Size::new(216.0, 140.0);
const PICTURE_AREA: f32 = 148.0;
const SLOT_PADDING: f32 = 10.0;
const SLOT_GAP: f32 = 4.0;
const TITLE_GAP: f32 = 8.0;
const BADGE: f32 = 34.0;
/// How far the app icon hangs over the picture's lower-left corner.
const OVERHANG: f32 = 7.0;
const LABEL_INSET: f32 = 6.0;
const LABEL_PADDING: f32 = 7.0;
/// A chord let go within this time switches without showing the row.
const REVEAL_DELAY: Duration = Duration::from_millis(120);
const CAPTURES: usize = 3;

#[derive(Clone, Debug, Default)]
pub(crate) struct Switcher {
    entries: Vec<SwitchEntry>,
    pictures: HashMap<String, Handle>,
    capture: Option<iced::task::Handle>,
    row: Row,
    selected: usize,
    revision: u64,
    epoch: u64,
    session: Option<u64>,
    reading: bool,
    reread: bool,
    placing: bool,
    window: Option<window::Id>,
}

#[derive(Clone, Debug)]
pub(crate) enum SwitcherMessage {
    Loaded(u64, Result<SwitcherSnapshot, String>),
    Picture(u64, String, Handle),
    Reveal(u64),
    Placed(u64, Result<bool, String>),
    /// The clicked window, or none when the click hit no window.
    Pick(u64, Option<usize>),
    Focused(Result<(), String>),
}

/// The row's measurements, taken once as the switcher opens because its window keeps one
/// size, and the window it is scrolled to.
#[derive(Clone, Debug, Default)]
struct Row {
    slots: Vec<f32>,
    width: f32,
    title_lines: u16,
    first: usize,
}

impl Row {
    fn new(entries: &[SwitchEntry], room: iced::Size) -> Self {
        let slots: Vec<f32> = entries.iter().map(slot_width).collect();
        let typography = MeasureTypography::new(TextSize::Footnote)
            .weight(enzui_theme::text_defaults::weight(
                enzui_theme::WeightRung::Semibold,
            ))
            .pin_size_px(title_px());
        let fits = entries.iter().zip(&slots).all(|(entry, slot)| {
            enz_text_measure_width(&title(entry), typography) <= slot - 2.0 * SLOT_PADDING
        });
        let limit = room.width - 2.0 * (SCREEN_MARGIN + SHADOW_ROOM + PADDING);
        Self {
            width: span(&slots).min(limit.max(0.0)).ceil(),
            title_lines: if fits { 1 } else { 2 },
            slots,
            first: 0,
        }
    }

    fn slot_height(&self) -> f32 {
        2.0 * SLOT_PADDING + PICTURE_AREA + TITLE_GAP + self.title_height()
    }

    fn title_height(&self) -> f32 {
        (f32::from(self.title_lines) * line_box_px(title_px())).ceil()
    }

    fn window(&self) -> iced::Size {
        let edge = 2.0 * (SHADOW_ROOM + PADDING);
        iced::Size::new(self.width + edge, self.slot_height() + edge)
    }

    /// The windows in view: as many as fit from the first one, moved no further than it takes
    /// to show the selected one.
    fn visible(&self, selected: usize) -> std::ops::Range<usize> {
        let count = self.slots.len();
        if span(&self.slots) <= self.width {
            return 0..count;
        }
        let room = self.width - 2.0 * (count_width() + SLOT_GAP);
        let fits = |range: std::ops::Range<usize>| {
            self.slots
                .get(range)
                .is_some_and(|slots| span(slots) <= room)
        };
        let mut start = self.first.min(selected);
        while start < selected && !fits(start..selected + 1) {
            start += 1;
        }
        let mut end = selected + 1;
        while end < count && fits(start..end + 1) {
            end += 1;
        }
        while start > 0 && fits(start - 1..end) {
            start -= 1;
        }
        start..end
    }

    /// The window whose slot holds `point`, in the switcher window's coordinates.
    fn at(&self, point: iced::Point, selected: usize) -> Option<usize> {
        let visible = self.visible(selected);
        let slots = self.slots.get(visible.clone())?;
        let y = point.y - SHADOW_ROOM - PADDING;
        let mut x = point.x - SHADOW_ROOM - PADDING - (self.width - span(slots)) / 2.0;
        if !(0.0..self.slot_height()).contains(&y) {
            return None;
        }
        for (index, slot) in visible.zip(slots) {
            if (0.0..*slot).contains(&x) {
                return Some(index);
            }
            x -= slot + SLOT_GAP;
        }
        None
    }
}

fn span(slots: &[f32]) -> f32 {
    slots.iter().sum::<f32>() + SLOT_GAP * slots.len().saturating_sub(1) as f32
}

fn title_px() -> f32 {
    ui_px(12.0)
}

fn count_width() -> f32 {
    ui_px(44.0)
}

/// The window's own shape, never enlarged.
fn picture_size(entry: &SwitchEntry) -> iced::Size {
    let iced::Size { width, height } = entry.size;
    if width < 1.0 || height < 1.0 {
        return PICTURE;
    }
    let scale = (PICTURE.width / width)
        .min(PICTURE.height / height)
        .min(1.0);
    iced::Size::new(
        (width * scale).round().max(BADGE),
        (height * scale).round().max(BADGE),
    )
}

fn slot_width(entry: &SwitchEntry) -> f32 {
    (picture_size(entry).width + OVERHANG).max(ui_px(118.0)) + 2.0 * SLOT_PADDING
}

fn app_name(entry: &SwitchEntry) -> Option<String> {
    enzimos_shell::search::catalogue::app_identity(&entry.class).0
}

/// The window's title without the app's name, which the icon already gives.
fn title(entry: &SwitchEntry) -> String {
    let name = app_name(entry);
    let title = name
        .as_deref()
        .and_then(|name| entry.title.strip_suffix(name))
        .and_then(|rest| rest.trim_end().strip_suffix(['—', '–', '-', '|']))
        .map_or(entry.title.as_str(), str::trim_end);
    if title.is_empty() {
        name.unwrap_or_else(|| entry.class.clone())
    } else {
        title.to_owned()
    }
}

fn accessible_name(entry: &SwitchEntry) -> String {
    let name = window_name(entry);
    match entry.desktop {
        Some(number) => {
            tr!("shell-desktop-2", "arg0" => name, "arg1" => number.to_string())
        }
        None => name,
    }
}

fn window_name(entry: &SwitchEntry) -> String {
    match app_name(entry) {
        Some(name) if entry.title.is_empty() => name,
        Some(name) if !entry.title.contains(&name) => format!("{name} — {}", entry.title),
        _ if entry.title.is_empty() => entry.class.clone(),
        _ => entry.title.clone(),
    }
}

fn app_icon<'a>(entry: &SwitchEntry, size: f32) -> Element<'a, Message> {
    match &entry.image {
        Some(path) => enzimos_shell::app_icons::icon(path, size).into_element(size),
        None => enz_icon("app-window").size(size).into_element(),
    }
}

/// The number alone where the picture is too narrow for the word.
fn desktop_label<'a>(
    number: u64,
    width: f32,
    palette: &enzui_theme::Palette,
) -> Element<'a, Message> {
    let px = ui_px(11.0);
    let label = tr!("shell-desktop-number", "arg0" => number.to_string());
    let typography = MeasureTypography::new(TextSize::Footnote)
        .weight(enzui_theme::text_defaults::weight(
            enzui_theme::WeightRung::Semibold,
        ))
        .pin_size_px(px);
    let edges = 2.0 * (LABEL_INSET + LABEL_PADDING);
    let label = if enz_text_measure_width(&label, typography) + edges <= width {
        label
    } else {
        number.to_string()
    };
    let (fill, line, text) = (palette.surface, palette.border, palette.text);
    container(
        enz_text(label)
            .size_px(px)
            .weight_rung(enzui_theme::WeightRung::Semibold)
            .into_element(),
    )
    .padding([2.0, LABEL_PADDING])
    .style(move |_| container::Style {
        background: Some(fill.into()),
        border: iced::border::rounded(line_box_px(px))
            .width(1.0)
            .color(line),
        text_color: Some(text),
        ..Default::default()
    })
    .into()
}

/// The window's picture with its desktop's label when that is another one.
fn labelled_picture<'a>(
    entry: &SwitchEntry,
    handle: Option<&Handle>,
    palette: &enzui_theme::Palette,
) -> Element<'a, Message> {
    let picture = picture(entry, handle, palette);
    let Some(number) = entry.desktop else {
        return picture;
    };
    let width = picture_size(entry).width;
    stack![
        picture,
        container(desktop_label(number, width, palette))
            .width(width + OVERHANG)
            .align_x(iced::Alignment::End)
            .padding(LABEL_INSET),
    ]
    .into()
}

/// The window's picture with its app's icon on the corner. Until there is a picture, and for
/// a window that gives none, a plain shape of the same size holds the icon.
fn picture<'a>(
    entry: &SwitchEntry,
    handle: Option<&Handle>,
    palette: &enzui_theme::Palette,
) -> Element<'a, Message> {
    let size = picture_size(entry);
    let radius = (size.width.min(size.height) * 0.06).clamp(6.0, 14.0);
    let frame = |content: Element<'a, Message>, fill, line, shadow| {
        container(content)
            .center_x(size.width)
            .center_y(size.height)
            .style(move |_| container::Style {
                background: Some(iced::Background::Color(fill)),
                border: iced::border::rounded(radius).width(1.0).color(line),
                shadow,
                ..Default::default()
            })
    };
    let Some(handle) = handle else {
        let icon = 48.0_f32.min(size.width).min(size.height);
        return container(frame(
            app_icon(entry, icon),
            palette.surface_elevated,
            palette.control_border,
            iced::Shadow::default(),
        ))
        .padding(iced::Padding::default().left(OVERHANG).bottom(OVERHANG))
        .into();
    };
    let shadow = iced::Shadow {
        color: iced::Color::from_rgba(0.0, 0.0, 0.0, 0.3),
        offset: iced::Vector::new(0.0, 2.0),
        blur_radius: 8.0,
    };
    let picture = image(handle.clone())
        .width(size.width)
        .height(size.height)
        .content_fit(iced::ContentFit::Cover)
        .border_radius(radius);
    stack![
        container(frame(
            picture.into(),
            palette.surface,
            palette.border,
            shadow
        ))
        .padding(iced::Padding::default().left(OVERHANG).bottom(OVERHANG)),
        container(app_icon(entry, BADGE))
            .width(size.width + OVERHANG)
            .height(size.height + OVERHANG)
            .align_y(iced::Alignment::End),
    ]
    .into()
}

/// How many windows are out of view on one side.
fn hidden_count<'a>(count: usize, left: bool) -> Element<'a, Message> {
    let label = match (count, left) {
        (0, _) => String::new(),
        (_, true) => format!("‹ {count}"),
        (_, false) => format!("{count} ›"),
    };
    container(
        enz_text(label)
            .size_px(ui_px(13.0))
            .weight_rung(enzui_theme::WeightRung::Semibold)
            .into_element(),
    )
    .center_x(count_width())
    .into()
}

impl Shell {
    pub(crate) fn switcher_command(&mut self, command: Command) -> Task<Message> {
        if command == Command::SwitchState {
            return self.refresh_switcher();
        }
        let compositor = self.compositor.clone();
        Task::perform(
            async move { compositor.switcher_action(command).await },
            |result| Message::Switcher(SwitcherMessage::Focused(result)),
        )
    }
    fn refresh_switcher(&mut self) -> Task<Message> {
        if self.switcher.reading {
            self.switcher.reread = true;
            return Task::none();
        }
        self.switcher.reading = true;
        self.switcher.epoch = self.switcher.epoch.wrapping_add(1);
        let epoch = self.switcher.epoch;
        let compositor = self.compositor.clone();
        Task::perform(
            async move { compositor.switcher_snapshot().await },
            move |result| Message::Switcher(SwitcherMessage::Loaded(epoch, result)),
        )
    }
    fn close_switcher(&mut self) -> Task<Message> {
        self.switcher.session = None;
        self.switcher.placing = false;
        self.switcher.capture = None;
        self.switcher.pictures.clear();
        self.switcher.entries.clear();
        self.switcher
            .window
            .take()
            .map_or_else(Task::none, window::close)
    }
    fn scroll_switcher(&mut self) {
        let visible = self.switcher.row.visible(self.switcher.selected);
        self.switcher.row.first = visible.start;
    }
    /// Sizes the switcher's window in the compositor, then opens it.
    fn reveal_switcher(&mut self) -> Task<Message> {
        let Some(session) = self.switcher.session else {
            return Task::none();
        };
        if self.switcher.placing || self.switcher.window.is_some() {
            return Task::none();
        }
        self.switcher.placing = true;
        let compositor = self.compositor.clone();
        let size = self.switcher.row.window();
        Task::perform(
            async move { compositor.switcher_place(session, size).await },
            move |placed| Message::Switcher(SwitcherMessage::Placed(session, placed)),
        )
    }
    /// Takes the windows' pictures, the selected one first and then outwards from it.
    fn capture_switcher(&mut self, session: u64, scale: f32) -> Task<Message> {
        let selected = self.switcher.selected;
        let mut order: Vec<_> = self.switcher.entries.iter().enumerate().collect();
        order.sort_by_key(|(index, _)| index.abs_diff(selected));
        let pixels = |length: f32| ((length * scale).ceil() as u32).max(1);
        let jobs: Vec<_> = order
            .into_iter()
            .map(|(_, entry)| {
                let size = picture_size(entry);
                let window = entry.target.stable_id.clone();
                let capture = enzimos_shell::previews::capture_window(
                    self.root.clone(),
                    entry.target.address.clone(),
                    entry.title_bar,
                    pixels(size.width),
                    pixels(size.height),
                );
                async move { capture.await.ok().map(|picture| (window, picture)) }
            })
            .collect();
        let pictures = stream::iter(jobs)
            .buffer_unordered(CAPTURES)
            .filter_map(std::future::ready);
        let (task, handle) = Task::run(pictures, move |(window, picture)| {
            Message::Switcher(SwitcherMessage::Picture(session, window, picture))
        })
        .abortable();
        self.switcher.capture = Some(handle.abort_on_drop());
        task
    }
    pub(crate) fn switcher_message(&mut self, message: SwitcherMessage) -> Task<Message> {
        match message {
            SwitcherMessage::Loaded(epoch, result) if epoch == self.switcher.epoch => {
                self.switcher.reading = false;
                if std::mem::take(&mut self.switcher.reread) {
                    return self.refresh_switcher();
                }
                let Ok(state) = result else {
                    return self.close_switcher();
                };
                self.switcher.revision = state.revision;
                let Some(session) = state.session else {
                    return self.close_switcher();
                };
                let started = self.switcher.session != Some(session);
                let close = if started {
                    self.close_switcher()
                } else {
                    Task::none()
                };
                self.switcher.session = Some(session);
                self.switcher.selected = state.selected;
                if state.entries.len() < 2 {
                    self.switcher.entries = state.entries;
                    return close;
                }
                if started {
                    self.switcher.row = Row::new(&state.entries, state.room);
                    self.switcher.entries = state.entries;
                    self.scroll_switcher();
                    let reveal = Task::perform(tokio::time::sleep(REVEAL_DELAY), move |()| {
                        Message::Switcher(SwitcherMessage::Reveal(session))
                    });
                    return Task::batch([
                        close,
                        self.capture_switcher(session, state.scale),
                        reveal,
                    ]);
                }
                if let Some(point) = state.press {
                    let index = self.switcher.row.at(point, state.selected);
                    return self.switcher_message(SwitcherMessage::Pick(state.revision, index));
                }
                self.scroll_switcher();
                self.reveal_switcher()
            }
            SwitcherMessage::Reveal(session) if self.switcher.session == Some(session) => {
                self.reveal_switcher()
            }
            SwitcherMessage::Placed(session, placed)
                if self.switcher.session == Some(session) && self.switcher.placing =>
            {
                self.switcher.placing = false;
                if placed != Ok(true) || self.switcher.window.is_some() {
                    return Task::none();
                }
                let size = self.switcher.row.window();
                let (id, open) = window::open(window_settings(
                    "dev.enzim.Switcher",
                    size.width,
                    size.height,
                ));
                self.switcher.window = Some(id);
                open.map(Message::Opened)
            }
            SwitcherMessage::Picture(session, window, picture)
                if self.switcher.session == Some(session) =>
            {
                self.switcher.pictures.insert(window, picture);
                Task::none()
            }
            SwitcherMessage::Reveal(..)
            | SwitcherMessage::Placed(..)
            | SwitcherMessage::Picture(..) => Task::none(),
            SwitcherMessage::Loaded(..) => Task::none(),
            SwitcherMessage::Pick(revision, index)
                if self.switcher.session.is_some()
                    && revision == self.switcher.revision
                    && index.is_none_or(|index| index < self.switcher.entries.len()) =>
            {
                let compositor = self.compositor.clone();
                Task::perform(
                    async move { compositor.switcher_pick(revision, index).await },
                    |result| Message::Switcher(SwitcherMessage::Focused(result)),
                )
            }
            SwitcherMessage::Pick(..) => Task::none(),
            SwitcherMessage::Focused(result) => {
                if let Err(error) = result {
                    self.notice = Some(error);
                }
                self.refresh_switcher()
            }
        }
    }
    pub(crate) fn owns_switcher(&self, id: window::Id) -> bool {
        self.switcher.window == Some(id)
    }
    pub(crate) fn switcher_view(&self, id: window::Id) -> Option<Element<'_, Message>> {
        if self.switcher.window != Some(id) {
            return None;
        }
        let palette = self.window_tokens(Some(id)).palette;
        let accent = palette.accent;
        let row_state = &self.switcher.row;
        let visible = row_state.visible(self.switcher.selected);
        let total = self.switcher.entries.len();
        let mut announcement = enzimos_shell::i18n::tr("shell-switch-windows").to_owned();
        let slots: Vec<Element<'_, Message>> = self
            .switcher
            .entries
            .iter()
            .zip(&row_state.slots)
            .enumerate()
            .skip(visible.start)
            .take(visible.len())
            .map(|(index, (entry, width))| {
                let selected = index == self.switcher.selected;
                let handle = self.switcher.pictures.get(&entry.target.stable_id);
                let caption = enz_text(title(entry))
                    .size_px(title_px())
                    .align(TextAlign::Center)
                    .wrap(row_state.title_lines > 1)
                    .lines(row_state.title_lines)
                    .weight_rung(if selected {
                        enzui_theme::WeightRung::Semibold
                    } else {
                        enzui_theme::WeightRung::Regular
                    });
                let slot = container(
                    column![
                        container(labelled_picture(entry, handle, &palette))
                            .center_x(Length::Fill)
                            .center_y(PICTURE_AREA),
                        container(caption.into_element())
                            .center_x(Length::Fill)
                            .height(row_state.title_height()),
                    ]
                    .spacing(TITLE_GAP),
                )
                .padding(SLOT_PADDING)
                .width(*width)
                .height(row_state.slot_height())
                .style(move |_| container::Style {
                    background: selected.then(|| iced::Color { a: 0.25, ..accent }.into()),
                    border: iced::Border {
                        radius: 14.0.into(),
                        width: if selected { 2.0 } else { 0.0 },
                        color: accent,
                    },
                    ..Default::default()
                });
                let name = accessible_name(entry);
                if selected {
                    announcement = tr!("shell-of-3", "arg0" => name.clone(), "arg1" => (index + 1).to_string(), "arg2" => total.to_string());
                }
                let id = enzui_core::identity::derive_id("switcher", &entry.target.stable_id);
                let action = enzui_widgets::clickable::enz_clickable(
                    slot,
                    Message::Switcher(SwitcherMessage::Pick(self.switcher.revision, Some(index))),
                )
                .aria_label(name.clone())
                .id(id.clone())
                .into_element();
                // The compositor keeps keyboard focus on the previous window.
                // Announce only the current choice, even when the visible strip scrolls.
                SemanticsContainer::leaf(
                    action,
                    listbox_option(name, selected, index + 1, total)
                        .default_action()
                        .live(Some(Live::Off)),
                )
                .id(id)
                .into()
            })
            .collect();
        let choices: Element<'_, Message> = SemanticsContainer::new(
            row(slots).spacing(SLOT_GAP),
            listbox(announcement).live(Some(Live::Polite)),
        )
        .id("switcher-choices".into())
        .into();
        let content = if visible.len() == total {
            choices
        } else {
            row![
                hidden_count(visible.start, true),
                container(choices).center_x(Length::Fill),
                hidden_count(total - visible.end, false),
            ]
            .align_y(iced::Alignment::Center)
            .into()
        };
        let body = container(content)
            .padding(PADDING)
            .center(Length::Fill)
            .style(move |_| container::Style {
                text_color: Some(palette.text),
                ..Default::default()
            });
        Some(self.transient_glass_lifted(id, body, 22.0, SHADOW_ROOM))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_row_keeps_the_selected_window_in_view_and_clicks_find_it() {
        let mut row = Row {
            slots: (0..20u16).map(|n| 140.0 + f32::from(n % 5) * 25.0).collect(),
            width: 1000.0,
            title_lines: 1,
            first: 0,
        };
        for selected in (0..20).chain((0..20).rev()).chain([19, 0, 12]) {
            let visible = row.visible(selected);
            assert!(visible.contains(&selected), "{selected} in {visible:?}");
            let slots = &row.slots[visible.clone()];
            assert!(span(slots) + 2.0 * (count_width() + SLOT_GAP) <= row.width);
            let before = span(&row.slots[visible.start..selected]);
            let x = SHADOW_ROOM + PADDING + (row.width - span(slots)) / 2.0 + before + 20.0;
            assert_eq!(row.at(iced::Point::new(x, 100.0), selected), Some(selected));
            row.first = visible.start;
        }
        assert_eq!(row.at(iced::Point::new(5.0, 100.0), 0), None);
    }
}
