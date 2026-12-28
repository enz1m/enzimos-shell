use super::{Detail, Message, Rows, message};
use crate::{Message as ShellMessage, Shell};
use enzimos_shell::{
    clipboard::{
        content::Kind,
        entries::{Entry, Look},
    },
    i18n::{self, tr},
    plugins::view::Visual,
    tr,
};
use enzui_core::{
    placement::{Alignment, Placement, Side},
    virtual_sequence::{ItemProvider, KeyedProvider, SequenceKey},
};
use enzui_theme::{FontRole, WeightRung, text_scale};
use enzui_widgets::{
    anchored_overlay::dismissible_anchored_menu,
    button::{ButtonIconPosition, ButtonKind, ButtonSize, enz_button},
    file_icon::{FileIconQuery, enz_file_icon},
    icon::enz_icon,
    image::{EnzImageFit, enz_image_handle},
    list_row_surface::enz_list_row_surface,
    menu::{EnzMenuItem, enz_menu},
    scroll_view::enz_scroll_view,
    search_field::enz_search_field,
    text::{EnzText, TextSize, enz_text},
    toolbar_icon::enz_toolbar_icon,
    virtual_list::enz_virtual_list,
};
use iced::{
    Alignment as Align, Color, Element, Length,
    widget::{
        column, container,
        image::Handle,
        mouse_area, responsive, row, space,
        text::{Ellipsis, Wrapping},
    },
};
use std::rc::Rc;

pub(super) const LIST: &str = "clipboard-list";
/// Most copied files the preview names.
pub(super) const FILES: usize = 200;
const LIST_WIDTH: f32 = 232.0;
const INSET: f32 = 12.0;
const TILE_RADIUS: f32 = 14.0;
/// How much of a long text the preview lays out.
const SHOWN_TEXT: usize = 4000;

pub(super) fn row_height() -> f32 {
    text_scale::effective().apply_px(46.0).max(46.0)
}
fn px(size: f32) -> f32 {
    text_scale::effective().apply_px(size)
}

impl ItemProvider<Entry> for Rows {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }
    fn item(&self, index: u64) -> Option<Entry> {
        self.0.get(usize::try_from(index).ok()?).cloned()
    }
}
impl KeyedProvider<Entry> for Rows {
    fn key(&self, index: u64) -> Option<SequenceKey> {
        let entry = self.0.get(usize::try_from(index).ok()?)?;
        Some(SequenceKey::new(entry.id.to_string()))
    }
}

fn single_line(text: impl Into<String>) -> EnzText {
    enz_text(text)
        .wrapping(Wrapping::None)
        .ellipsis(Ellipsis::End)
}
fn kind(entry: &Entry) -> &'static str {
    match (&entry.look, &entry.content.kind) {
        (Look::Text, _) => tr("shell-text"),
        (Look::Code, _) => tr("shell-clipboard-code"),
        (Look::Color(_), _) => tr("shell-color"),
        (Look::Link, _) => tr("shell-clipboard-link"),
        (Look::Image, _) => tr("shell-clipboard-picture"),
        (
            Look::Files,
            Kind::Files {
                folder: true,
                count: 1,
                ..
            },
        ) => tr("shell-clipboard-folder"),
        (Look::Files, Kind::Files { count: 1, .. }) => tr("shell-clipboard-file"),
        (Look::Files, _) => tr("shell-files"),
    }
}
fn age(entry: &Entry) -> String {
    match entry.copied.elapsed().as_secs() / 60 {
        0 => tr("shell-now").to_owned(),
        minutes @ 1..=59 => i18n::count("relative-past-minutes", minutes),
        minutes => i18n::count("relative-past-hours", minutes / 60),
    }
}
/// The web address without its scheme, as host and the rest.
fn address(link: &str) -> (&str, &str) {
    let link = link.trim();
    let bare = link.split_once("://").map_or(link, |(_, rest)| rest);
    let end = bare.find(['/', '?', '#']).unwrap_or(bare.len());
    let (host, rest) = bare.split_at(end);
    (host, if rest == "/" { "" } else { rest })
}
fn title(entry: &Entry) -> String {
    match entry.look {
        Look::Link => {
            let (host, rest) = address(&entry.content.preview);
            format!("{host}{rest}")
        }
        Look::Code => entry
            .text()
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or_default()
            .trim()
            .chars()
            .take(80)
            .collect(),
        _ => entry
            .content
            .preview
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    }
}
fn detail_line(entry: &Entry) -> String {
    match entry.look {
        Look::Text => i18n::count("shell-clipboard-characters", entry.text().chars().count()),
        Look::Code => i18n::count("shell-clipboard-lines", entry.text().lines().count()),
        Look::Color([red, green, blue]) => format!("RGB {red}, {green}, {blue}"),
        Look::Image | Look::Files => entry.content.preview.clone(),
        Look::Link => kind(entry).to_owned(),
    }
}
fn glyph<'a>(entry: &Entry, size: f32, backdrop: Color) -> Element<'a, ShellMessage> {
    let named = |name: &str| {
        container(
            enz_icon(name)
                .size((size * 0.68).round())
                .tint_theme_subtle_on(backdrop)
                .into_element(),
        )
        .center(Length::Fixed(size))
        .into()
    };
    match entry.look {
        Look::Text => named("type"),
        Look::Code => named("code"),
        Look::Link => named("link"),
        Look::Color(color) => container(
            swatch(color, size * 0.4)
                .width(size * 0.8)
                .height(size * 0.8),
        )
        .center(Length::Fixed(size))
        .into(),
        Look::Image | Look::Files => match crate::plugin_clipboard::visual(&entry.content) {
            Some(Visual::Image(handle)) => picture(handle, 7.0)
                .width(Length::Fixed(size))
                .height(Length::Fixed(size))
                .into(),
            Some(Visual::File(query)) => enz_file_icon(query).size(size).into_element(),
            Some(Visual::Glyph(name)) => named(name),
            None => named("image"),
        },
    }
}
fn picture<'a>(handle: Handle, radius: f32) -> container::Container<'a, ShellMessage> {
    container(
        enz_image_handle(handle)
            .fit(EnzImageFit::Cover)
            .radius(radius)
            .width(Length::Fill)
            .height(Length::Fill)
            .into_element(),
    )
}
fn swatch<'a>([red, green, blue]: [u8; 3], radius: f32) -> container::Container<'a, ShellMessage> {
    container(space()).style(move |theme: &iced::Theme| container::Style {
        background: Some(Color::from_rgb8(red, green, blue).into()),
        border: iced::Border {
            radius: radius.into(),
            width: 1.0,
            color: Color {
                a: 0.12,
                ..theme.palette().background.base.text
            },
        },
        ..Default::default()
    })
}
fn note<'a>(
    icon: &str,
    heading: &'a str,
    text: String,
    backdrop: Color,
) -> Element<'a, ShellMessage> {
    container(
        column![
            enz_icon(icon)
                .size(36.0)
                .tint_theme_subtle_on(backdrop)
                .into_element(),
            space().height(8),
            enz_text(heading)
                .size_px(px(15.0))
                .weight_rung(WeightRung::Semibold)
                .into_element(),
            enz_text(text)
                .size_px(px(13.0))
                .muted_on(backdrop)
                .align(enzui_widgets::text::TextAlign::Center)
                .into_element(),
        ]
        .spacing(3)
        .align_x(Align::Center),
    )
    .padding([0, 28])
    .center(Length::Fill)
    .into()
}

impl Shell {
    pub(crate) fn clipboard_bar_item(&self, primary: bool) -> Element<'_, ShellMessage> {
        let id = enzimos_shell::bar_layout::CLIPBOARD;
        let mut content = row![
            enz_icon("clipboard")
                .size(f32::from(self.metrics.icon))
                .into_element()
        ]
        .spacing(7)
        .align_y(Align::Center);
        let mut label = tr("shell-clipboard").to_owned();
        // The bar only reserves the preview's room; a surface that screen captures leave out
        // draws it there.
        if let Some((text, visual, budget)) = self.plugin_bar_preview(id).filter(|_| primary) {
            label = format!(
                "{label}. {}",
                tr!("shell-clipboard-copied", "arg0" => text.to_owned())
            );
            let room = enzimos_shell::plugins::view::bar_preview(
                text,
                visual,
                budget,
                self.metrics,
                false,
            );
            content = content.push(enzimos_shell::bounds_probe::probe(room, move |bounds| {
                ShellMessage::PrivatePreviewSlot(id.to_owned(), bounds)
            }));
        }
        enzimos_shell::bar_item::trigger(
            enzui_widgets::clickable::enz_clickable(
                content,
                ShellMessage::Plugin(crate::plugin_panel::Message::Toggle(id.into())),
            ),
            self.metrics,
        )
        .aria_label(label)
        .id(format!("plugin-element:{id}").into())
        .into_element()
    }

    pub(crate) fn clipboard_panel_view(&self) -> Element<'_, ShellMessage> {
        let palette = self.tokens().palette;
        let state = &self.clipboard;
        if state.entries.is_empty() {
            let empty = match self.clipboard_notice() {
                Some((text, action)) => container(self.clipboard_notice_line(text, action))
                    .center(Length::Fill)
                    .into(),
                None => note(
                    "clipboard",
                    tr("shell-clipboard-empty"),
                    tr("shell-clipboard-empty-note").to_owned(),
                    palette.surface,
                ),
            };
            return iced::widget::stack![
                empty,
                container(self.clipboard_menu())
                    .width(Length::Fill)
                    .align_x(Align::End)
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .apply_inset();
        }
        let search = enz_search_field(&state.query, |query| message(Message::Query(query)))
            .placeholder(tr("shell-search"))
            .id("clipboard-search")
            .radius(17.0)
            .on_clear(message(Message::Query(String::new())))
            .focus_on_mount(true)
            .width(Length::Fill)
            .into_element();
        let list = column![
            row![search, self.clipboard_menu()]
                .spacing(4)
                .align_y(Align::Center),
        ]
        .extend(
            self.clipboard_notice()
                .map(|(text, action)| self.clipboard_notice_line(text, action)),
        )
        .push(responsive(move |size| self.clipboard_list(size.height)).height(Length::Fill))
        .spacing(8)
        .width(LIST_WIDTH);
        let tile = Color {
            a: if palette.is_dark() { 0.07 } else { 0.055 },
            ..palette.text
        };
        let preview = match state.selected() {
            Some(entry) => self.clipboard_preview(entry, palette.surface),
            None => note(
                "search",
                tr("shell-clipboard-nothing-found"),
                String::new(),
                palette.surface,
            ),
        };
        row![
            list,
            container(preview)
                .width(Length::Fill)
                .height(Length::Fill)
                .clip(true)
                .style(move |_| container::Style {
                    background: Some(tile.into()),
                    border: iced::border::rounded(TILE_RADIUS),
                    ..Default::default()
                })
        ]
        .spacing(INSET)
        .height(Length::Fill)
        .apply_inset()
    }

    /// Why copies are missing, and what brings them back.
    fn clipboard_notice(&self) -> Option<(&'static str, Option<(&'static str, Message)>)> {
        let state = &self.clipboard;
        if !self.desired_settings.clipboard.enabled {
            Some((
                tr("shell-clipboard-off"),
                Some((tr("shell-settings"), Message::Settings)),
            ))
        } else if state.paused {
            Some((
                tr("shell-clipboard-paused"),
                Some((tr("shell-clipboard-resume"), Message::Pause(false))),
            ))
        } else if state.too_large {
            Some((tr("shell-clipboard-too-large"), None))
        } else {
            None
        }
    }
    fn clipboard_notice_line(
        &self,
        text: &'static str,
        action: Option<(&'static str, Message)>,
    ) -> Element<'_, ShellMessage> {
        row![
            enz_text(text)
                .size(TextSize::Footnote)
                .muted_on(self.tokens().palette.surface)
                .width(if action.is_some() && self.clipboard.entries.is_empty() {
                    Length::Shrink
                } else {
                    Length::Fill
                })
                .into_element()
        ]
        .extend(action.map(|(label, action)| {
            enz_button(label, message(action))
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .into_element()
        }))
        .spacing(8)
        .align_y(Align::Center)
        .into()
    }
    fn clipboard_menu(&self) -> Element<'_, ShellMessage> {
        let state = &self.clipboard;
        let trigger = enz_toolbar_icon("ellipsis", message(Message::Menu(!state.menu)))
            .aria_label(tr("shell-options-short"))
            .tooltip("")
            .active(state.menu)
            .id("clipboard-options".into())
            .into_element();
        let popup = state.menu.then(|| {
            let pause = if state.paused {
                EnzMenuItem::command(
                    "pause",
                    tr("shell-clipboard-resume"),
                    message(Message::Pause(false)),
                )
                .icon("play")
            } else {
                EnzMenuItem::command(
                    "pause",
                    tr("shell-clipboard-pause"),
                    message(Message::Pause(true)),
                )
                .icon("pause")
                .enabled(self.desired_settings.clipboard.enabled)
            };
            enz_menu()
                .width(240.0)
                .label(tr("shell-options-short"))
                .id_prefix("clipboard-option")
                .push_item(pause)
                .push_item(
                    EnzMenuItem::command(
                        "clear",
                        tr("shell-clipboard-clear"),
                        message(Message::Clear),
                    )
                    .icon("eraser")
                    .enabled(!state.entries.is_empty()),
                )
                .push_item(
                    EnzMenuItem::command(
                        "settings",
                        tr("shell-clipboard-settings"),
                        message(Message::Settings),
                    )
                    .icon("settings"),
                )
                .roving_self(true)
                .into_element()
        });
        dismissible_anchored_menu(
            trigger,
            popup,
            Placement::new(Side::Bottom)
                .alignment(Alignment::End)
                .gap(4.0),
            || message(Message::Menu(false)),
        )
    }
    fn clipboard_list(&self, height: f32) -> Element<'_, ShellMessage> {
        let state = &self.clipboard;
        state.height.set(height);
        let selected = state.selected;
        let text = f32::from(self.metrics.text);
        let backdrop = self.tokens().palette.surface;
        enz_virtual_list(
            Rc::clone(&state.rows),
            row_height(),
            move |_, entry: &Entry| entry_row(entry, selected == Some(entry.id), text, backdrop),
        )
        .viewport_height(height)
        .scroll_offset(state.offset)
        .on_scroll(|viewport| message(Message::Scrolled(viewport.absolute_offset().y)))
        .overscan(3)
        .keyboard_scroll(false)
        .id(LIST.into())
        .height(Length::Fill)
        .into_element()
    }
    fn clipboard_preview<'a>(
        &'a self,
        entry: &Entry,
        backdrop: Color,
    ) -> Element<'a, ShellMessage> {
        let detail = self
            .clipboard
            .detail
            .as_ref()
            .filter(|(id, _)| *id == entry.id)
            .map(|(_, detail)| detail.clone());
        let pin = if entry.pinned {
            ("pin-off", tr("shell-a11y-unpin"))
        } else {
            ("pin", tr("shell-a11y-pin"))
        };
        let icon = |(name, label): (&'static str, &'static str), press| {
            enz_toolbar_icon(name, message(press))
                .aria_label(label)
                .tooltip(label)
                .into_element()
        };
        column![
            container(content(entry, detail, backdrop))
                .width(Length::Fill)
                .height(Length::Fill)
                .clip(true),
            column![
                single_line(detail_line(entry))
                    .size_px(px(12.0))
                    .muted_on(backdrop)
                    .into_element(),
                row![
                    enz_button(tr("shell-clipboard-paste"), message(Message::Paste))
                        .kind(ButtonKind::Accent)
                        .icon("corner-down-left")
                        .icon_position(ButtonIconPosition::Trailing)
                        .into_element(),
                    enz_button(tr("shell-copy"), message(Message::Copy))
                        .kind(ButtonKind::Secondary)
                        .into_element(),
                    space().width(Length::Fill),
                    icon(pin, Message::Pin),
                    icon(("trash-2", tr("shell-clipboard-delete")), Message::Remove),
                ]
                .spacing(6)
                .align_y(Align::Center)
            ]
            .spacing(9)
            .padding(iced::Padding {
                top: 10.0,
                right: 12.0,
                bottom: 12.0,
                left: 12.0
            })
        ]
        .into()
    }
}

trait Inset<'a> {
    fn apply_inset(self) -> Element<'a, ShellMessage>;
}
impl<'a, T: Into<Element<'a, ShellMessage>>> Inset<'a> for T {
    fn apply_inset(self) -> Element<'a, ShellMessage> {
        container(self)
            .padding(INSET)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

fn entry_row<'a>(
    entry: &Entry,
    selected: bool,
    text: f32,
    backdrop: Color,
) -> Element<'a, ShellMessage> {
    let id = entry.id;
    let title = title(entry);
    let when = match entry.look {
        Look::Text | Look::Code => format!("{}, {}", detail_line(entry), age(entry)),
        _ => format!("{}, {}", kind(entry), age(entry)),
    };
    let mut label = format!("{title}. {when}");
    let mut line = row![
        glyph(entry, 28.0, backdrop),
        column![
            single_line(title)
                .size_px(text)
                .weight_rung(WeightRung::Medium)
                .width(Length::Fill)
                .into_element(),
            single_line(when)
                .size_px(px(12.0))
                .muted_on(backdrop)
                .width(Length::Fill)
                .into_element(),
        ]
        .width(Length::Fill),
    ]
    .spacing(10)
    .align_y(Align::Center);
    if entry.pinned {
        label = format!("{label}. {}", tr("shell-clipboard-pinned"));
        line = line.push(
            enz_icon("pin")
                .size(13.0)
                .tint_theme_subtle_on(backdrop)
                .into_element(),
        );
    }
    mouse_area(
        enz_list_row_surface(line, message(Message::Press(id)))
            .selected(selected)
            .label(label)
            .id(format!("clipboard-entry-{id}").into())
            .row_height(row_height())
            .outer_gutter(0.0)
            .content_padding(9.0)
            .embedded(true)
            .into_element(),
    )
    .on_enter(message(Message::Enter(id)))
    .on_exit(message(Message::Leave(id)))
    .into()
}

pub(super) fn picker_row_height(open: bool) -> f32 {
    if open {
        px(60.0).max(60.0)
    } else {
        px(36.0).max(36.0)
    }
}
/// A copy in the list at the pointer; `open` shows more of it. `named` replaces what it is
/// and when it was copied.
pub(super) fn picker_row<'a>(
    entry: Option<&Entry>,
    named: Option<&'static str>,
    open: bool,
    text: f32,
    backdrop: Color,
    id: String,
    press: ShellMessage,
) -> Element<'a, ShellMessage> {
    let about = named.map_or_else(
        || {
            entry.map_or_else(String::new, |entry| {
                format!("{}, {}", kind(entry), age(entry))
            })
        },
        str::to_owned,
    );
    let title = entry.map_or_else(|| about.clone(), title);
    let label = format!("{title}. {about}");
    // A long text shows its second line instead of what it is.
    let long = open
        && named.is_none()
        && entry.is_some_and(|entry| !entry.text().is_empty())
        && title.chars().count() > 36;
    let mark = if open { 34.0 } else { 22.0 };
    let icon = match entry {
        Some(entry) => glyph(entry, mark, backdrop),
        None => container(
            enz_icon("type")
                .size((mark * 0.68).round())
                .tint_theme_subtle_on(backdrop)
                .into_element(),
        )
        .center(Length::Fixed(mark))
        .into(),
    };
    let title = if long {
        enz_text(title.chars().take(160).collect::<String>())
            .wrapping(Wrapping::WordOrGlyph)
            .ellipsis(Ellipsis::End)
    } else {
        single_line(title)
    };
    let mut words = column![
        title
            .size_px(text)
            .weight_rung(if open {
                WeightRung::Medium
            } else {
                WeightRung::Regular
            })
            .width(Length::Fill)
            .into_element()
    ]
    .width(Length::Fill);
    if long {
        words = words.height((text * 2.7).ceil());
    } else if open && entry.is_some() {
        words = words.push(
            single_line(about)
                .size_px(px(12.0))
                .muted_on(backdrop)
                .width(Length::Fill)
                .into_element(),
        );
    }
    let mut line = row![container(icon).center_x(34.0), words]
        .spacing(8)
        .align_y(Align::Center);
    if entry.is_some_and(|entry| entry.pinned) {
        line = line.push(
            enz_icon("pin")
                .size(13.0)
                .tint_theme_subtle_on(backdrop)
                .into_element(),
        );
    }
    enz_list_row_surface(line, press)
        .selected(open)
        .label(label)
        .id(id.into())
        .row_height(picker_row_height(open))
        .outer_gutter(0.0)
        .content_padding(7.0)
        .embedded(true)
        .into_element()
}

/// The whole copy, as large as the preview allows.
fn content<'a>(
    entry: &Entry,
    detail: Option<Detail>,
    backdrop: Color,
) -> Element<'a, ShellMessage> {
    let reading = |text: EnzText| {
        enz_scroll_view(
            container(text.width(Length::Fill).into_element())
                .padding([13, 15])
                .width(Length::Fill),
        )
        .height(Length::Fill)
        .into_element()
    };
    let shown = || entry.text().chars().take(SHOWN_TEXT).collect::<String>();
    match entry.look {
        Look::Text => {
            let text = shown();
            let size = match text.chars().count() {
                ..=80 => 19.0,
                81..=320 => 17.0,
                _ => 14.0,
            };
            reading(
                enz_text(text)
                    .size_px(px(size))
                    .wrapping(Wrapping::WordOrGlyph),
            )
        }
        Look::Code => reading(
            enz_text(shown())
                .size_px(px(12.5))
                .font_role(FontRole::Monospace)
                .wrapping(Wrapping::WordOrGlyph),
        ),
        Look::Color(color) => {
            let [red, green, blue] = color.map(f32::from);
            let ink = if red * 0.299 + green * 0.587 + blue * 0.114 > 140.0 {
                Color::BLACK
            } else {
                Color::WHITE
            };
            iced::widget::stack![
                swatch(color, TILE_RADIUS)
                    .width(Length::Fill)
                    .height(Length::Fill),
                container(
                    enz_text(entry.text().trim())
                        .size_px(px(19.0))
                        .weight_rung(WeightRung::Semibold)
                        .color(ink)
                        .into_element()
                )
                .padding([13, 15])
                .align_bottom(Length::Fill)
            ]
            .into()
        }
        Look::Link => {
            let (host, rest) = address(entry.text());
            let mut lines = column![
                enz_icon("link")
                    .size(26.0)
                    .tint_theme_subtle_on(backdrop)
                    .into_element(),
                space().height(10),
                enz_text(host)
                    .size_px(px(19.0))
                    .weight_rung(WeightRung::Semibold)
                    .wrapping(Wrapping::WordOrGlyph)
                    .into_element(),
            ]
            .spacing(4);
            if !rest.is_empty() {
                lines = lines.push(
                    enz_text(rest.chars().take(SHOWN_TEXT).collect::<String>())
                        .size_px(px(14.0))
                        .muted_on(backdrop)
                        .wrapping(Wrapping::WordOrGlyph)
                        .into_element(),
                );
            }
            enz_scroll_view(container(lines).padding([15, 15]).width(Length::Fill))
                .height(Length::Fill)
                .into_element()
        }
        Look::Image => {
            let handle = match detail {
                Some(Detail::Picture(handle)) => Some(handle),
                _ => entry.content.image.clone(),
            };
            let Some(handle) = handle else {
                return space().into();
            };
            let fitted = responsive(move |area| {
                let picture = picture(handle.clone(), TILE_RADIUS);
                let picture = match &handle {
                    // As large as the picture shows, so that its own corners are round.
                    Handle::Rgba { width, height, .. } => {
                        let (width, height) = (*width as f32, *height as f32);
                        let scale = (area.width / width).min(area.height / height);
                        picture.width(width * scale).height(height * scale)
                    }
                    _ => picture,
                };
                container(picture).center(Length::Fill)
            });
            container(fitted).padding(INSET).into()
        }
        Look::Files => {
            let Some(Detail::Files(files)) = detail else {
                return space().into();
            };
            enz_scroll_view(
                column(files.into_iter().map(|(name, folder)| {
                    let query = if folder {
                        FileIconQuery::directory()
                    } else {
                        FileIconQuery::file_name(name.clone())
                    };
                    row![
                        enz_file_icon(query).size(36.0).into_element(),
                        enz_text(name)
                            .size_px(px(14.0))
                            .wrapping(Wrapping::WordOrGlyph)
                            .width(Length::Fill)
                            .into_element(),
                    ]
                    .spacing(10)
                    .align_y(Align::Center)
                    .into()
                }))
                .spacing(8)
                .padding([13, 15]),
            )
            .height(Length::Fill)
            .into_element()
        }
    }
}
