//! What the search field opens: the places last opened from it, or the
//! results while typing, beside the settings of the marked one.
use super::{Message as Parent, Page, SEARCH_FIELD, SettingsApp};
use enzimos_shell::i18n::tr;
use enzimos_shell::settings::Metric;
use enzimos_shell::settings_catalog::{self, Entry, SearchDestination, SearchGroup, SearchRank};
use enzimos_shell::system_settings::Panel;
use enzimos_shell::tr;
use enzui_core::virtual_sequence::{ItemProvider, KeyedProvider, SequenceKey};
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    divider::enz_divider,
    icon::enz_icon,
    listbox_shape::{listbox, listbox_option},
    pressable::{PressableStyle, PressableTokens, enz_pressable},
    scroll_view::{ScrollTranslation, enz_scroll_view},
    semantics_container::SemanticsContainer,
    text::enz_text,
    virtual_list::enz_virtual_list,
    virtual_scroll::{RevealAlignment, reveal_offset_at},
};
use iced::{
    Alignment, Element, Length, Padding, Point, Task,
    keyboard::{Key, Modifiers, key::Named},
    widget::{Column, column, container, row, space, stack},
    window,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

const REMEMBERED: usize = 6;
const WIDTH: f32 = 760.0;
const LIST_WIDTH: f32 = 240.0;
const NARROW_WIDTH: f32 = 340.0;
/// The narrowest window with room for the settings beside the list.
const DETAIL_FROM: f32 = 780.0;
const HEADER: f32 = 30.0;
const ROW: f32 = 48.0;
const FOOTER: f32 = 44.0;
const HEIGHT: f32 = HEADER + REMEMBERED as f32 * ROW;
/// The titlebar above the popup, and the edges around it.
const OUTSIDE: f32 = 84.0;
const MOST_LINKS: usize = 8;
const MOST_SECTIONS: usize = 3;
/// How long the mark stays on an entry before its values are read.
const REST: Duration = Duration::from_millis(120);
const LIST: &str = "settings-find-list";
/// Holds what Tab reaches after the field.
pub(super) const TAB_STOPS: &str = "settings-find-tab-stops";

#[derive(Clone, Debug)]
pub(super) enum Message {
    Launched(Result<(), String>),
    Press,
    Shown(bool),
    Hover(usize, Point),
    /// The mouse button went down or up.
    Held(bool),
    /// The next entry, or the previous one.
    Move(bool),
    Rested(u64),
    /// The marked entry, or the one at a position in the list.
    Open(Option<usize>),
    OpenSection(&'static str),
    OpenSetting(&'static str),
    Forget(Option<usize>),
    Clear,
}

#[derive(Default)]
pub(super) struct State {
    pub open: bool,
    entries: Vec<SearchGroup>,
    marked: usize,
    recent: Vec<String>,
    scroll: ScrollTranslation,
    /// Rebuilds the list at its top when it holds something else.
    list: u64,
    pointer: Option<Point>,
    /// A drag that began on a control keeps the mark while it crosses the list.
    held: bool,
    rest: u64,
    settled: Option<Panel>,
    /// The popup's half of a page is being built.
    building: Cell<bool>,
    built: RefCell<HashSet<String>>,
}

impl State {
    pub(super) fn read() -> Self {
        Self {
            recent: recent_path()
                .and_then(|path| std::fs::read_to_string(path).ok())
                .map(|text| parse_recent(&text))
                .unwrap_or_default(),
            ..Self::default()
        }
    }
    pub(super) fn note_row(&self, route: &str) {
        if self.building.get() {
            self.built.borrow_mut().insert(route.to_owned());
        }
    }
    /// The reading the marked entry shows, once the mark rests on it.
    pub(super) fn panel(&self) -> Option<Panel> {
        self.settled.filter(|_| self.open)
    }
    fn mark(&mut self, index: usize) {
        self.marked = index.min(self.entries.len().saturating_sub(1));
        self.settled = None;
        self.rest = self.rest.wrapping_add(1);
    }
    fn remember(&mut self, id: String) {
        self.recent.retain(|known| *known != id);
        self.recent.insert(0, id);
        self.recent.truncate(REMEMBERED);
    }
}

struct Rows(Vec<String>);

impl ItemProvider<()> for Rows {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }
    fn item(&self, index: u64) -> Option<()> {
        (index < self.len()).then_some(())
    }
}

impl KeyedProvider<()> for Rows {
    fn key(&self, index: u64) -> Option<SequenceKey> {
        Some(SequenceKey::new(
            self.0.get(usize::try_from(index).ok()?)?.as_str(),
        ))
    }
}

fn result_icon<'a>(entry: &SearchGroup) -> Element<'a, Parent> {
    let icon = match entry.destination {
        SearchDestination::External(app) => {
            if let Some(path) = enzimos_shell::icon_theme::lookup(app.id(), 48) {
                return enzimos_shell::app_icons::icon(&path, 16.0).into_element(16.0);
            }
            app.icon()
        }
        _ => entry.category.icon(),
    };
    enz_icon(icon).size(16.0).into_element()
}

fn row_id(destination: SearchDestination) -> String {
    format!("settings-find-{}", destination.id())
}

fn send(message: Message) -> Parent {
    Parent::SearchPopup(message)
}

impl SettingsApp {
    /// Whether rows are being built for the popup, over a page that can hold
    /// the same settings.
    pub(super) fn in_popup(&self) -> bool {
        self.search_popup.building.get()
    }
    /// Builds what only the page itself shows.
    pub(super) fn page_only<T>(&self, build: impl FnOnce() -> T) -> Option<T> {
        (!self.in_popup()).then(build)
    }
    /// Keeps the popup's controls apart from the same ones on the page.
    pub(super) fn scoped(&self, id: String) -> String {
        if self.in_popup() {
            format!("find-{id}")
        } else {
            id
        }
    }
    /// A setting that needs its page, as a row that opens it there.
    pub(super) fn page_link_row<'a>(&self, route: &'static str) -> Element<'a, Parent> {
        self.setting_link(route)
            .map_or_else(|| space().into(), |link| link.row(true))
    }

    fn setting_link(&self, route: &'static str) -> Option<Link> {
        self.search_popup.note_row(route);
        settings_catalog::find(route).map(|entry| Link {
            title: entry.title(),
            icon: settings_catalog::icon(route),
            route,
            open: Message::OpenSetting(route),
        })
    }

    pub(super) fn search_shows(&self, category: Page, entry: Option<Entry>) -> bool {
        self.category_available(category)
            && (self.layout_preview || category != Page::Notifications)
            && entry.is_none_or(|entry| {
                (self.layout_preview || !matches!(entry.page(), "plugins" | "bar-layout"))
                    && (entry.page() != "wallpaper" || self.wallpaper.supported)
                    && (entry.route != "appearance/theme_file" || self.theme_file_shown())
                    && entry
                        .route
                        .strip_prefix("dock/")
                        .is_none_or(|route| self.dock_route_shown(route))
                    && self.route_shown(entry)
            })
    }

    fn recent_entry(&self, id: &str) -> Option<SearchGroup> {
        let destination = SearchDestination::from_id(id)?;
        let (category, title) = match destination {
            SearchDestination::External(_) => return None,
            SearchDestination::Page(page) => (page, page.title()),
            SearchDestination::Section(route) => {
                let section = settings_catalog::find_section(route)?;
                if !self.section_available(section) {
                    return None;
                }
                (section.category, tr(section.label))
            }
        };
        self.search_shows(category, None).then_some(SearchGroup {
            destination,
            category,
            title,
            controls: Vec::new(),
            rank: SearchRank::Context,
        })
    }

    fn typing(&self) -> bool {
        !self.filter.trim().is_empty()
    }

    fn find_entries(&self) -> Vec<SearchGroup> {
        if self.typing() {
            settings_catalog::search_groups(&self.filter, |category, entry| {
                self.search_shows(category, entry)
            })
        } else {
            let recent = &self.search_popup.recent;
            recent
                .iter()
                .filter_map(|id| self.recent_entry(id))
                .collect()
        }
    }

    /// Lists again what the field finds, with the first entry marked.
    pub(super) fn list_search(&mut self) -> Task<Parent> {
        self.search_popup.entries = self.find_entries();
        self.search_popup.scroll = ScrollTranslation::default();
        self.search_popup.list = self.search_popup.list.wrapping_add(1);
        self.search_popup.pointer = None;
        self.mark_entry(0)
    }

    /// Lists again after what this computer offers became known, keeping the mark.
    pub(super) fn refresh_search(&mut self) {
        let entries = self.find_entries();
        let popup = &mut self.search_popup;
        let marked = popup.entries.get(popup.marked).map(|e| e.destination);
        popup.entries = entries;
        popup.marked = marked
            .and_then(|marked| popup.entries.iter().position(|e| e.destination == marked))
            .unwrap_or(0);
    }

    fn mark_entry(&mut self, index: usize) -> Task<Parent> {
        self.search_popup.mark(index);
        self.leave_popup_controls();
        self.rest_on_mark()
    }

    fn rest_on_mark(&self) -> Task<Parent> {
        let popup = &self.search_popup;
        if !popup.open || self.marked_panel().is_none() {
            return Task::none();
        }
        let rest = popup.rest;
        Task::perform(async { tokio::time::sleep(REST).await }, move |()| {
            send(Message::Rested(rest))
        })
    }

    fn marked_panel(&self) -> Option<Panel> {
        let popup = &self.search_popup;
        match popup.entries.get(popup.marked)?.destination {
            SearchDestination::Section("sound/output" | "sound/input") => Some(Panel::Sound),
            SearchDestination::Section("power/blank") => Some(Panel::Power),
            _ => None,
        }
    }

    fn leave_popup_controls(&mut self) {
        self.menu = None;
        self.numeric.leave_popup();
    }

    pub(super) fn open_search(&mut self) -> Task<Parent> {
        if self.search_popup.open || self.closing {
            return Task::none();
        }
        self.search_popup.open = true;
        self.list_search()
    }

    pub(super) fn close_search(&mut self) {
        self.search_popup.open = false;
        self.search_popup.held = false;
        self.search_popup.mark(0);
        self.leave_popup_controls();
    }

    /// Leaves search for the page that opens.
    pub(super) fn leave_search(&mut self) {
        self.close_search();
        self.filter.clear();
        let _ = self.list_search();
    }

    pub(super) fn search_popup_message(&mut self, message: Message) -> Task<Parent> {
        match message {
            Message::Press | Message::Shown(true) if !self.search_popup.open => self.open_search(),
            Message::Shown(false) if self.search_popup.open => {
                self.close_search();
                Task::none()
            }
            Message::Hover(index, point) => {
                let popup = &mut self.search_popup;
                let before = popup.pointer.replace(point);
                // Rows that scroll under a resting pointer, and a pointer on
                // its way to the settings beside them, keep the mark.
                let aimed = before.is_some_and(|before| {
                    let along = (point.y - before.y).abs();
                    along >= 1.0 && point.x - before.x <= along
                });
                if aimed && !popup.held && index != popup.marked && index < popup.entries.len() {
                    self.mark_entry(index)
                } else {
                    window::invalidate(window::Invalidation::none())
                }
            }
            Message::Held(held) => {
                self.search_popup.held = held && self.search_popup.open;
                window::invalidate(window::Invalidation::none())
            }
            // The marked place is out of sight while the popup is closed.
            Message::Move(_) | Message::Open(None) if !self.search_popup.open => self.open_search(),
            Message::Move(next) => {
                let popup = &self.search_popup;
                let to = if next {
                    (popup.marked + 1).min(popup.entries.len().saturating_sub(1))
                } else {
                    popup.marked.saturating_sub(1)
                };
                if to == popup.marked {
                    return window::invalidate(window::Invalidation::none());
                }
                let marked = self.mark_entry(to);
                Task::batch([marked, self.reveal_mark()])
            }
            Message::Rested(rest) if rest == self.search_popup.rest && self.search_popup.open => {
                self.search_popup.settled = self.marked_panel();
                Task::batch([
                    self.read_system(false),
                    window::invalidate(window::Invalidation::none()),
                ])
            }
            Message::Launched(result) => {
                if let Err(error) = result {
                    self.error = Some(error);
                }
                Task::none()
            }
            Message::Open(index) => {
                let popup = &self.search_popup;
                let Some(entry) = popup.entries.get(index.unwrap_or(popup.marked)) else {
                    return Task::none();
                };
                let open = match entry.destination {
                    SearchDestination::External(app) => {
                        self.close_search();
                        return if app == settings_catalog::Shortcut::Settings {
                            Task::none()
                        } else {
                            Task::perform(app.open(), |result| send(Message::Launched(result)))
                        };
                    }
                    SearchDestination::Page(page) => Parent::Page(page),
                    SearchDestination::Section(route) => Parent::RevealSection(route),
                };
                self.open_found(entry.destination, open)
            }
            Message::OpenSection(route) => self.open_marked(Parent::RevealSection(route)),
            Message::OpenSetting(route) => self.open_marked(Parent::Reveal(route)),
            Message::Forget(index) => {
                let popup = &mut self.search_popup;
                let index = index.unwrap_or(popup.marked);
                let Some(entry) = popup.entries.get(index) else {
                    return Task::none();
                };
                let id = entry.destination.id();
                popup.recent.retain(|known| *known != id);
                popup.entries.remove(index);
                let marked = popup.marked - usize::from(index < popup.marked);
                Task::batch([
                    self.mark_entry(marked),
                    self.save_recent(),
                    iced::widget::operation::focus(SEARCH_FIELD),
                ])
            }
            Message::Clear => {
                self.search_popup.recent.clear();
                self.close_search();
                let listed = self.list_search();
                Task::batch([
                    listed,
                    self.save_recent(),
                    iced::widget::operation::focus(SEARCH_FIELD),
                ])
            }
            Message::Press | Message::Shown(_) | Message::Rested(_) => {
                window::invalidate(window::Invalidation::none())
            }
        }
    }

    fn open_marked(&mut self, open: Parent) -> Task<Parent> {
        let popup = &self.search_popup;
        match popup.entries.get(popup.marked).map(|e| e.destination) {
            Some(destination) => self.open_found(destination, open),
            None => Task::none(),
        }
    }

    fn open_found(&mut self, destination: SearchDestination, open: Parent) -> Task<Parent> {
        self.search_popup.remember(destination.id());
        let saved = self.save_recent();
        self.close_search();
        Task::batch([self.update_message(open), saved])
    }

    fn save_recent(&self) -> Task<Parent> {
        let Some(path) = recent_path() else {
            return Task::none();
        };
        let recent = self.search_popup.recent.clone();
        let number = NEXT_SAVE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Task::future(async move {
            let _ =
                tokio::task::spawn_blocking(move || save_in_order(number, &path, &recent)).await;
        })
        .discard()
    }

    fn reveal_mark(&self) -> Task<Parent> {
        let popup = &self.search_popup;
        let rows = enzui_core::virtual_sequence::HeightModel::new(popup.entries.len(), ROW);
        let current = popup.scroll.get().y;
        let height = self.search_height() - HEADER;
        reveal_offset_at(
            &rows,
            popup.marked,
            height,
            current,
            RevealAlignment::Nearest,
        )
        .filter(|y| *y != current)
        .map_or_else(Task::none, |y| {
            iced::widget::operation::scroll_to(
                LIST,
                iced::widget::scrollable::AbsoluteOffset { x: 0.0, y },
                iced::widget::operation::Animation::Instant,
            )
        })
    }

    pub(super) fn search_detail_shown(&self) -> bool {
        self.viewport_width >= DETAIL_FROM
    }

    fn search_height(&self) -> f32 {
        HEIGHT.min((self.viewport_height - OUTSIDE).max(HEADER + ROW))
    }

    pub(super) fn search_subscription(&self) -> iced::Subscription<Parent> {
        if !self.search_popup.open {
            return iced::Subscription::none();
        }
        iced::event::listen_with(|event, _, _| match event {
            iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)) => {
                Some(send(Message::Held(true)))
            }
            iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => {
                Some(send(Message::Held(false)))
            }
            _ => None,
        })
    }

    /// The titlebar's search field with its popup.
    pub(super) fn search_field(&self) -> Element<'_, Parent> {
        let popup = &self.search_popup;
        let marked = popup.entries.get(popup.marked);
        let removes = self.filter.is_empty() && popup.open && marked.is_some();
        let mut field =
            enzui_widgets::search_field::enz_titlebar_search(&self.filter, Parent::Filter)
                .placeholder(tr("shell-find-a-setting"))
                .id(SEARCH_FIELD)
                .results_open(popup.open)
                .on_results_open(|open| send(Message::Shown(open)))
                .on_press(send(Message::Press))
                .on_key(move |key: &Key, modifiers: Modifiers| {
                    if !modifiers.is_empty() {
                        return None;
                    }
                    match key {
                        Key::Named(Named::ArrowDown) => Some(send(Message::Move(true))),
                        Key::Named(Named::ArrowUp) => Some(send(Message::Move(false))),
                        Key::Named(Named::Delete) if removes => Some(send(Message::Forget(None))),
                        _ => None,
                    }
                });
        if let Some(entry) = marked {
            field = field.on_submit(send(Message::Open(None)));
            if popup.open {
                field = field.active_descendant(Some(row_id(entry.destination).into()));
            }
        }
        if marked.is_some() || self.typing() {
            // A collapsed field shows its popup before it reports it as open.
            let detail = popup.open
                && marked.is_some()
                && self.search_detail_shown()
                && popup
                    .entries
                    .iter()
                    .any(|entry| !matches!(entry.destination, SearchDestination::External(_)));
            field = field
                .results_width(if detail { WIDTH } else { NARROW_WIDTH })
                .results(self.search_popup_view(detail));
        }
        field.into_element()
    }

    fn search_popup_view(&self, detail: bool) -> Element<'_, Parent> {
        let popup = &self.search_popup;
        let palette = self.tokens().palette;
        let Some(marked) = popup.entries.get(popup.marked) else {
            let title = tr!("shell-no-settings-match", "query" => self.filter.trim().to_owned());
            return SemanticsContainer::new(
                column![
                    enz_text(title.clone())
                        .size_px(self.text_px(13.0))
                        .wrap(true)
                        .into_element(),
                    enz_text(tr("shell-no-settings-match-hint"))
                        .size_px(self.text_px(12.0))
                        .wrap(true)
                        .muted_on(palette.surface)
                        .into_element(),
                ]
                .spacing(2)
                .padding([8, 10])
                .width(Length::Fill),
                enzui_widgets::listbox_shape::listbox_notice(title),
            )
            .into();
        };
        let height = self.search_height();
        if !detail {
            let rows = popup.entries.len() as f32 * ROW;
            return self.search_list(height.min(HEADER + rows));
        }
        row![
            container(self.search_list(height))
                .width(if settings_catalog::familiar(&self.filter).is_some_and(|alias| {
                    alias.destination == SearchDestination::Page(Page::Apps)
                }) {
                    NARROW_WIDTH
                } else {
                    LIST_WIDTH
                })
                .height(height)
                .padding(Padding::ZERO.right(6.0)),
            container(space().width(1.0).height(Length::Fill))
                .style(move |_| container::Style::default().background(palette.border)),
            container(self.search_detail(marked, height))
                .width(Length::Fill)
                .height(height),
        ]
        .height(height)
        .into()
    }

    fn search_list(&self, height: f32) -> Element<'_, Parent> {
        let popup = &self.search_popup;
        let palette = self.tokens().palette;
        let typing = self.typing();
        let label = tr(if typing {
            "shell-search-results"
        } else {
            "shell-last-opened-from-search"
        });
        let clear = (!typing).then(|| {
            container(
                enz_button(tr("shell-clear"), send(Message::Clear))
                    .kind(ButtonKind::Quiet)
                    .size(enzui_widgets::button::ButtonSize::Sm)
                    .id("settings-find-clear".into())
                    .into_element(),
            )
            .id(TAB_STOPS)
        });
        let header = row![
            enz_text(label)
                .size_px(self.text_px(11.0))
                .muted_on(palette.surface)
                .single_line_elided()
                .width(Length::Fill)
                .into_element(),
            clear,
        ]
        .align_y(Alignment::Center)
        .padding(Padding::ZERO.left(8.0).right(2.0))
        .height(HEADER);
        let keys = popup.entries.iter().map(|e| e.destination.id()).collect();
        let list = enz_virtual_list(Rc::new(Rows(keys)), ROW, move |index, ()| {
            self.search_row(index as usize)
        })
        .viewport_height((height - HEADER).max(0.0))
        .self_scrolling(popup.scroll.clone())
        .keyboard_scroll(false)
        .id(LIST.into())
        .into_element();
        let list = enzui_widgets::keyed_column::keyed_column(vec![(popup.list.to_string(), list)]);
        column![header, SemanticsContainer::new(list, listbox(label))].into()
    }

    fn search_row(&self, index: usize) -> Element<'_, Parent> {
        let popup = &self.search_popup;
        let palette = self.tokens().palette;
        let Some(entry) = popup.entries.get(index) else {
            return space().into();
        };
        let marked = index == popup.marked;
        let place = match entry.destination {
            SearchDestination::External(_) => tr("shell-app"),
            SearchDestination::Page(page) => page.group().title(),
            SearchDestination::Section(_) => entry.category.title(),
        };
        let found = entry
            .controls
            .iter()
            .map(|control| control.title())
            .find(|title| *title != entry.title);
        let place = found.map_or_else(|| place.to_owned(), |found| format!("{place} · {found}"));
        let place = settings_catalog::familiar(&self.filter)
            .filter(|alias| alias.destination == entry.destination)
            .map_or(place, settings_catalog::Alias::origin);
        let label = match entry.destination {
            SearchDestination::External(_) => entry.title.to_owned(),
            SearchDestination::Page(_) => {
                tr!("shell-search-open-page", "page" => entry.title.to_owned())
            }
            SearchDestination::Section(_) => {
                tr!("shell-search-open-section", "section" => entry.title.to_owned(),
                    "page" => entry.category.title().to_owned())
            }
        };
        let text = column![
            enz_text(entry.title)
                .size_px(self.text_px(13.0))
                .single_line_elided()
                .into_element(),
            enz_text(place)
                .size_px(self.text_px(11.0))
                .muted_on(palette.surface)
                .single_line_elided()
                .into_element(),
        ]
        .spacing(1)
        .width(Length::Fill);
        let removable = marked && !self.typing();
        let content = row![result_icon(entry), text]
            .align_y(Alignment::Center)
            .spacing(10);
        let mut tokens = PressableTokens::from_palette(&palette);
        tokens.row_chip_selected_bg = enzui_widgets::sidebar_row::selected_tint(&palette);
        let button = enz_pressable(content.into(), send(Message::Open(Some(index))))
            .style(PressableStyle::Row)
            .selected(marked)
            .tokens(tokens)
            .padding(Padding::from([4.0, 8.0]).right(if removable { 32.0 } else { 8.0 }))
            .min_height(ROW - 2.0)
            .min_height_center()
            .width(Length::Fill)
            .semantics(listbox_option(
                label,
                marked,
                index + 1,
                popup.entries.len(),
            ))
            .id(row_id(entry.destination).into())
            .into_element();
        let remove = removable.then(|| {
            container(
                enzui_widgets::toolbar_icon::enz_toolbar_icon(
                    "x",
                    send(Message::Forget(Some(index))),
                )
                .size(22.0, 14.0)
                .aria_label(tr!("shell-remove-3", "arg0" => entry.title.to_owned()))
                .tooltip("")
                .id("settings-find-remove".into())
                .into_element(),
            )
            .width(Length::Fill)
            .height(ROW - 2.0)
            .padding(Padding::ZERO.right(6.0))
            .align_x(iced::alignment::Horizontal::Right)
            .align_y(Alignment::Center)
        });
        let scroll = popup.scroll.clone();
        iced::widget::mouse_area(
            container(stack![button].push(remove))
                .height(ROW)
                .width(Length::Fill),
        )
        .on_move(move |point| {
            let y = point.y + index as f32 * ROW - scroll.get().y;
            send(Message::Hover(index, Point::new(point.x, y)))
        })
        .into()
    }

    fn search_detail(&self, entry: &SearchGroup, height: f32) -> Element<'_, Parent> {
        let palette = self.tokens().palette;
        self.search_popup.building.set(true);
        self.search_popup.built.borrow_mut().clear();
        let rows = self.search_detail_rows(entry);
        self.search_popup.building.set(false);
        let footer = row![
            result_icon(entry),
            enz_text(
                if matches!(entry.destination, SearchDestination::External(_)) {
                    entry.title
                } else {
                    entry.category.title()
                }
            )
            .size_px(self.text_px(12.0))
            .muted_on(palette.surface)
            .single_line_elided()
            .width(Length::Fill)
            .into_element(),
            enz_button(tr("shell-open"), send(Message::Open(None)))
                .kind(ButtonKind::Primary)
                .size(enzui_widgets::button::ButtonSize::Sm)
                .id("settings-find-open".into())
                .into_element(),
        ]
        .align_y(Alignment::Center)
        .spacing(8)
        .padding([0, 12])
        .height(FOOTER - 1.0);
        let scroll = enz_scroll_view(
            container(rows)
                .padding(Padding::from([4.0, 8.0]))
                .width(Length::Fill),
        )
        .height(height - FOOTER)
        .keyboard_scroll(false)
        .scrollbar_tokens(self.tokens().scrollbar)
        .backdrop(palette.surface)
        .into_element();
        let body = column![scroll, enz_divider().into_element(), footer];
        // A new entry starts at its top.
        enzui_widgets::keyed_column::keyed_column(vec![(
            entry.destination.id(),
            container(body).id(TAB_STOPS).into(),
        )])
        .into()
    }

    fn search_detail_rows(&self, entry: &SearchGroup) -> Column<'_, Parent> {
        let shared = match entry.destination {
            SearchDestination::External(app) => {
                use settings_catalog::Shortcut;
                let description = tr(match app {
                    Shortcut::Tasks => "shell-processes-and-resources",
                    Shortcut::Files => "shell-folders-and-documents",
                    Shortcut::Settings => "shell-desktop-and-appearance",
                    Shortcut::Overview => "shell-super-key-overview",
                    Shortcut::Launcher => "shell-apps",
                });
                return column![
                    row![
                        result_icon(entry),
                        enz_text(entry.title)
                            .size_px(self.text_px(17.0))
                            .into_element()
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                    enz_text(description).wrap(true).into_element(),
                    settings_catalog::familiar(&self.filter).map(|alias| enz_text(alias.origin())
                        .muted_on(self.tokens().palette.surface)
                        .into_element()),
                ]
                .spacing(10)
                .padding(10);
            }
            SearchDestination::Section(route) => self.section_rows(route),
            SearchDestination::Page(page) => self.page_rows(page),
        };
        let known = shared.is_some();
        let mut rows = column![].spacing(2);
        if let Some(shared) = shared {
            rows = rows.push(shared);
        } else if let SearchDestination::Page(page) = entry.destination {
            rows = rows.push(self.summary_line(page));
        }
        let mut links = Vec::new();
        let whole_page = matches!(entry.destination, SearchDestination::Page(_));
        for control in &entry.controls {
            // Both desktop styles have sizes, some with the same name.
            if whole_page
                && settings_catalog::section_of(control.route)
                    .is_some_and(|section| !self.section_available(section))
            {
                continue;
            }
            if !self.search_popup.built.borrow().contains(control.route) {
                links.extend(self.setting_link(control.route));
            }
        }
        if known && entry.destination.route() != "appearance/theme" {
            return rows.extend(link_rows(links));
        }
        let section = match entry.destination {
            SearchDestination::External(_) => None,
            SearchDestination::Section(route) => settings_catalog::find_section(route),
            SearchDestination::Page(page) => {
                let sections = self.sections(page);
                if sections.len() > 1 {
                    for section in sections.into_iter().take(MOST_LINKS) {
                        let title = tr(section.label);
                        // A setting can be named like the section it is in.
                        if links.iter().any(|link| link.title == title) {
                            continue;
                        }
                        links.push(Link {
                            title,
                            icon: settings_catalog::icon(section.route),
                            route: section.route,
                            open: Message::OpenSection(section.route),
                        });
                    }
                    return rows.extend(link_rows(links));
                }
                sections.first().copied()
            }
        };
        let others = section
            .into_iter()
            .flat_map(settings_catalog::section_entries)
            .filter(|other| {
                self.search_shows(entry.category, Some(*other))
                    && !self.search_popup.built.borrow().contains(other.route)
            })
            .take(MOST_LINKS);
        for other in others {
            links.extend(self.setting_link(other.route));
        }
        if self.search_popup.built.borrow().is_empty() {
            rows = rows.push(self.summary_line(entry.category));
        }
        rows.extend(link_rows(links))
    }

    fn summary_line(&self, page: Page) -> Option<Element<'_, Parent>> {
        let summary = page.summary();
        // Some pages name their first section instead of describing themselves.
        if settings_catalog::SECTIONS
            .iter()
            .any(|s| s.category == page && tr(s.label) == summary)
        {
            return None;
        }
        Some(
            container(
                enz_text(summary)
                    .size_px(self.text_px(12.0))
                    .wrap(true)
                    .muted_on(self.tokens().palette.surface)
                    .into_element(),
            )
            .padding([8, 10])
            .into(),
        )
    }

    /// All rows of a short page whose sections can be used from here.
    fn page_rows(&self, page: Page) -> Option<Element<'_, Parent>> {
        let sections = self.sections(page);
        if sections.is_empty() || sections.len() > MOST_SECTIONS {
            return None;
        }
        let headed = sections.len() > 1;
        let mut rows = column![].spacing(2);
        for section in sections {
            let shown = self.section_rows(section.route)?;
            rows = rows
                .push(headed.then(|| {
                    container(
                        enz_text(tr(section.label))
                            .size_px(self.text_px(11.0))
                            .muted_on(self.tokens().palette.surface)
                            .into_element(),
                    )
                    .padding(Padding::from([4.0, 10.0]))
                }))
                .push(shown);
        }
        Some(rows.into())
    }

    /// The rows a page shows for a section, for sections whose controls act
    /// at once and need nothing else from their page.
    fn section_rows(&self, route: &str) -> Option<Element<'_, Parent>> {
        use enzimos_shell::desktop_preferences::OptionKey;
        let options = |keys: &[OptionKey]| {
            Column::with_children(keys.iter().map(|key| self.compositor_row(*key)))
                .spacing(2)
                .into()
        };
        Some(match route {
            "appearance/theme" => self.mode_setting(self.theme_choices()),
            "appearance/corners" => self.shape_rows().into(),
            "sizing/text_size" => column![
                self.text_size_setting(),
                self.metric_fields(&[Metric::Icon])
            ]
            .spacing(2)
            .into(),
            "sizing/frame_width" => self.metric_fields(&super::pages::FRAME_SIZES),
            "appearance/islands_height" => self.island_size_rows().into(),
            "shell/chrome_color" => self.chrome_settings(),
            "shell/bar" => self.bar_rows().into(),
            "shell/sidebar_enabled" => self.sidebar_rows().into(),
            "windows/tiling" => options(&[OptionKey::InnerGap, OptionKey::OuterGap]),
            "windows/border_size" => options(&[
                OptionKey::Border,
                OptionKey::BorderColor,
                OptionKey::BorderOpacity,
                OptionKey::InactiveBorderOpacity,
                OptionKey::Rounding,
                OptionKey::Animations,
                OptionKey::AnimationRate,
                OptionKey::AnimationStyle,
            ]),
            "windows/focus_pointer" => {
                options(&[OptionKey::FocusPointer, OptionKey::SwitcherAllDesktops])
            }
            "windows/pointer_speed" => options(&[
                OptionKey::PointerSpeed,
                OptionKey::PointerAcceleration,
                OptionKey::LeftHanded,
            ]),
            "windows/natural_scroll" => {
                options(&[OptionKey::NaturalScroll, OptionKey::ScrollSpeed])
            }
            "windows/tap_to_click" => options(&[
                OptionKey::TapToClick,
                OptionKey::DisableWhileTyping,
                OptionKey::Gestures,
            ]),
            "windows/repeat_delay" => column![
                self.keyboard_backlight_row(),
                options(&[
                    OptionKey::RepeatDelay,
                    OptionKey::RepeatRate,
                    OptionKey::CapsLock,
                    OptionKey::ComposeKey,
                    OptionKey::LayoutSwitch,
                    OptionKey::SuperKey,
                ])
            ]
            .spacing(2)
            .into(),
            "quick-search/enabled" => self.quick_search_rows().into(),
            "quick-search/apps" => self.quick_search_source_rows().into(),
            "quick-search/recent" => self.quick_search_privacy_rows().into(),
            "notifications/dnd" => self.notification_delivery_rows().into(),
            "notifications/position" => self.notification_toast_rows().into(),
            "notifications/history" => self.notification_history_rows().into(),
            "capture/format" => self.capture_image_rows().into(),
            "capture/container" => self.capture_recording_rows().into(),
            "display/rounded_corners" => self.screen_corner_rows().into(),
            "display/x11_sharp" => self.legacy_app_row(),
            "display/night_light" => self.night_light_rows(),
            "sound/output" => self.sound_output_rows().into(),
            "sound/input" => self.sound_input_rows().into(),
            "power/blank" => self.sleep_rows().into(),
            "windows/zoom" => self.seeing_rows().into(),
            "accessibility/sticky_keys" => self.typing_aid_rows().into(),
            "accessibility/keyboard" => self.bar_button_rows().into(),
            "datetime/language" => column![self.language_row(), self.format_rows()]
                .spacing(2)
                .into(),
            _ => return None,
        })
    }
}

/// A row that opens its place instead of acting in the popup.
struct Link {
    title: &'static str,
    icon: Option<&'static str>,
    route: &'static str,
    open: Message,
}

impl Link {
    fn row<'a>(self, icon: bool) -> Element<'a, Parent> {
        super::settings_row(self.title)
            .icon(self.icon.filter(|_| icon).unwrap_or(""))
            .action("", send(self.open))
            .id(format!("find-link-{}", self.route).into())
            .into_element()
    }
}

/// Icons only where every link has its own, so the titles line up.
fn link_rows<'a>(links: Vec<Link>) -> impl Iterator<Item = Element<'a, Parent>> {
    let icons = links.iter().all(|link| link.icon.is_some());
    links.into_iter().map(move |link| link.row(icons))
}

static NEXT_SAVE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn save_in_order(number: u64, path: &Path, recent: &[String]) {
    static SAVED: std::sync::Mutex<u64> = std::sync::Mutex::new(0);
    let mut saved = SAVED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if *saved >= number {
        return;
    }
    *saved = number;
    if let Err(error) = write_recent(path, recent) {
        eprintln!("enzimos-settings: could not remember the opened setting: {error}");
    }
}

fn recent_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    super::navigation::state_file("settings-search-recent")
}

/// One place per line, newest first. Places this version does not know are dropped.
fn parse_recent(text: &str) -> Vec<String> {
    let mut recent: Vec<String> = Vec::new();
    for id in text.lines() {
        let Some(id) = SearchDestination::from_id(id).map(SearchDestination::id) else {
            continue;
        };
        if recent.len() < REMEMBERED && !recent.contains(&id) {
            recent.push(id);
        }
    }
    recent
}

fn write_recent(path: &Path, recent: &[String]) -> std::io::Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let staged = path.with_extension("tmp");
    let _ = std::fs::remove_file(&staged);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&staged)?;
    for id in recent {
        writeln!(file, "{id}")?;
    }
    drop(file);
    std::fs::rename(&staged, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opened_places_are_kept_privately_and_unknown_ones_are_skipped() {
        use std::os::unix::fs::PermissionsExt;
        let folder = std::env::temp_dir().join(format!("settings-recent-{}", std::process::id()));
        let path = folder.join("recent");
        let mut state = State::default();
        for route in [
            "section/power/blank",
            "display",
            "section/sound/output",
            "sound",
            "section/display/night_light",
            "network",
            "section/power/blank",
            "bluetooth",
        ] {
            state.remember(route.into());
        }
        write_recent(&path, &state.recent).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(parse_recent(&text), state.recent);
        assert_eq!(state.recent.len(), REMEMBERED);
        assert_eq!(state.recent[..2], ["bluetooth", "section/power/blank"]);
        assert_eq!(
            parse_recent(&format!("gone\nsection/gone/too\n{text}")),
            state.recent
        );
    }

    #[test]
    fn values_are_read_only_for_the_entry_the_mark_rests_on() {
        let mut app = SettingsApp::model(
            enzimos_shell::settings::Store::at(
                std::env::temp_dir().join(format!("settings-popup-{}.json", std::process::id())),
            )
            .unwrap(),
        );
        app.search_popup.recent = vec!["section/sound/output".into(), "section/power/blank".into()];
        let _ = app.search_popup_message(Message::Press);
        let sound = app.search_popup.rest;
        let _ = app.search_popup_message(Message::Move(true));
        let _ = app.search_popup_message(Message::Rested(sound));
        assert_eq!(app.search_popup.panel(), None);
        let _ = app.search_popup_message(Message::Rested(app.search_popup.rest));
        assert_eq!(app.search_popup.panel(), Some(Panel::Power));
    }
}
