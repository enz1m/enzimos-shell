//! The panel before anything is typed: two rows of apps to open, recent files
//! and the folders at its foot, or in their place every app from A to Z.

use super::support::{CARD_OUTER_PADDING, CARD_PADDING, FIELD_SIZE, message, perform};
use super::{Message, State};
use crate::{Message as ShellMessage, Shell};
use enzimos_shell::search::{
    self, Category, Item, places,
    preferences::{Change, Preferences},
};
use enzimos_shell::tile_drag::TileDrag;
use iced::{Point, Task, widget::scrollable::AbsoluteOffset};

pub(super) const SCROLL_ID: &str = "quick-search-launcher";
pub(super) const GAP: f32 = 2.0;
pub(super) const ICON: f32 = 44.0;
pub(super) const SPACING: f32 = 6.0;
/// Two lines of a message and the space above them.
pub(super) const NOTICE: f32 = 44.0;
/// Between the field and what is below it.
pub(super) const TOP: f32 = 12.0;
const TILE_WIDTH: f32 = 92.0;
const PLACE_ICON: f32 = 26.0;
const RECENT_COLUMNS: usize = 2;
/// The rows of apps at the start.
const FIRST_ROWS: usize = 2;
/// Apps opened last that are among them, however rarely they are used.
const LAST_OPENED: usize = 4;
/// Rows of all apps shown at once; the half row says that there is more.
const ROWS: f32 = 5.45;
/// With more apps than this the letters beside the grid are worth their room.
const LETTERS_FROM: usize = 36;
pub(super) const LETTERS_WIDTH: f32 = 22.0;

fn scaled(px: f32) -> f32 {
    enzui_theme::text_scale::effective().apply_px(px)
}
pub(super) fn label_height() -> f32 {
    (scaled(12.0) * 1.4).ceil()
}
pub(super) fn heading_height() -> f32 {
    (scaled(12.0) * 1.4).ceil() + 11.0
}
pub(super) fn tile_height() -> f32 {
    ICON + 20.0 + label_height()
}
pub(super) fn recent_height() -> f32 {
    ((scaled(13.0) + scaled(11.5)) * 1.4).ceil() + 12.0
}
pub(super) fn place_height() -> f32 {
    PLACE_ICON + 16.0 + label_height()
}

/// Something in the panel the arrow keys can reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Spot {
    /// The button that shows all apps.
    Everything,
    Top(usize),
    All(usize),
    Recent(usize),
    Place(usize),
}

#[derive(Clone, Debug)]
pub(super) struct Drag {
    pub item: Item,
    pub at: Point,
    /// Where it lands among the first rows, if it is over them.
    pub slot: Option<usize>,
}

#[derive(Clone, Debug)]
pub(crate) enum Event {
    Places(places::Places),
    /// Shows all apps, or the start again.
    Everything(bool),
    Scrolled(f32),
    Letter(char),
    Drag(TileDrag),
    /// Pin an app to the first rows, or unpin it.
    Pin(String, bool),
    Place(std::path::PathBuf, bool),
    ClearRecent,
    /// Pick a folder to show beside the apps.
    AddPlace,
}

#[derive(Default)]
pub(crate) struct Launcher {
    /// Pinned apps in their order, then the rest by use.
    ranked: Vec<Item>,
    pins: usize,
    /// The apps in the rows at the start.
    first: Vec<Item>,
    /// Whether all apps were asked for.
    pub(super) everything: bool,
    /// Every app from A to Z, with the letter it is filed under.
    pub(super) apps: Vec<Item>,
    letters: Vec<(char, usize)>,
    pub(super) places: places::Places,
    pub(super) at: Option<Spot>,
    pub(super) offset: f32,
    /// Counts the times the grid started again at the top.
    pub(super) opening: u64,
    pub(super) drag: Option<Drag>,
}

/// The panel's measured parts, for one width and height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Layout {
    pub columns: usize,
    pub tile: f32,
    /// Whether the grid has all apps rather than the first rows.
    pub all: bool,
    /// The apps in the grid.
    pub apps: usize,
    /// Whether there are apps beyond those in the grid.
    pub more: bool,
    pub viewport: f32,
    pub recent: usize,
    pub places: usize,
    pub letters: bool,
    /// Taken from the grid for a message at the foot.
    pub notice: f32,
}

impl Layout {
    pub(super) fn pitch() -> f32 {
        tile_height() + GAP
    }
    fn content(&self) -> f32 {
        self.apps.div_ceil(self.columns) as f32 * Self::pitch()
    }
    pub(super) fn clipped_below(&self, offset: f32) -> bool {
        offset + self.viewport + 0.5 < self.content()
    }
    fn spot_y(&self, spot: Spot) -> Option<f32> {
        match spot {
            Spot::Top(index) | Spot::All(index) => {
                Some((index / self.columns) as f32 * Self::pitch())
            }
            _ => None,
        }
    }
    fn spot_at(&self, point: Point) -> Option<Spot> {
        let column = (point.x / (self.tile + GAP)).floor();
        let row = (point.y / Self::pitch()).floor();
        if column < 0.0 || row < 0.0 || column >= self.columns as f32 {
            return None;
        }
        let index = row as usize * self.columns + column as usize;
        (index < self.apps).then_some(if self.all {
            Spot::All(index)
        } else {
            Spot::Top(index)
        })
    }
    fn slot_at(&self, point: Point) -> Option<usize> {
        if self.all || self.apps == 0 || point.y < -Self::pitch() / 2.0 || point.y >= self.content()
        {
            return None;
        }
        let column = (point.x / (self.tile + GAP))
            .floor()
            .clamp(0.0, (self.columns - 1) as f32) as usize;
        let row = (point.y.max(0.0) / Self::pitch()).floor() as usize;
        Some((row * self.columns + column).min(self.apps - 1))
    }
    /// The rows the arrow keys move through, top to bottom.
    fn rows(&self) -> Vec<Vec<Spot>> {
        let mut rows = Vec::new();
        if self.more {
            rows.push(vec![Spot::Everything]);
        }
        let mut zone = |count: usize, columns: usize, spot: fn(usize) -> Spot| {
            for start in (0..count).step_by(columns.max(1)) {
                rows.push((start..(start + columns).min(count)).map(spot).collect());
            }
        };
        let app = if self.all { Spot::All } else { Spot::Top };
        zone(self.apps, self.columns, app);
        zone(self.recent, RECENT_COLUMNS, Spot::Recent);
        zone(self.places, self.places, Spot::Place);
        rows
    }
}

fn letter(item: &Item) -> char {
    enzui_core::palette::normalize(&item.title)
        .chars()
        .next()
        .and_then(|first| first.to_uppercase().next())
        .filter(|first| first.is_alphabetic())
        .unwrap_or('#')
}

impl Launcher {
    fn rebuild(&mut self, installed: &[Item], preferences: &Preferences) {
        let mut ranked =
            search::browse_installed_apps(installed.iter(), preferences, search::MAX_APP_RESULTS);
        self.apps.clone_from(&ranked);
        self.apps.sort_by_cached_key(|item| {
            (
                letter(item) != '#',
                enzui_core::palette::normalize(&item.title),
                item.id.clone(),
            )
        });
        self.letters.clear();
        for (index, item) in self.apps.iter().enumerate() {
            let letter = letter(item);
            if self.letters.last().is_none_or(|(last, _)| *last != letter) {
                self.letters.push((letter, index));
            }
        }
        let place = |item: &Item| {
            preferences
                .favorites
                .iter()
                .position(|favorite| *favorite == item.id)
        };
        self.pins = ranked.iter().filter(|item| place(item).is_some()).count();
        ranked.sort_by_key(|item| place(item).unwrap_or(usize::MAX));
        self.ranked = ranked;
    }
    /// Fills the first rows: the pinned apps, then those opened last and
    /// those used most, in the order of their use.
    fn choose(&mut self, count: usize, opened: &[String]) {
        let pins = self.pins.min(count);
        let free = count - pins;
        let rest = &self.ranked[self.pins..];
        let mut chosen: Vec<usize> = opened
            .iter()
            .filter_map(|id| rest.iter().position(|item| item.id == *id))
            .take(free.min(LAST_OPENED))
            .collect();
        for index in 0..rest.len() {
            if chosen.len() >= free {
                break;
            }
            if !chosen.contains(&index) {
                chosen.push(index);
            }
        }
        chosen.sort_unstable();
        self.first = self.ranked[..pins]
            .iter()
            .chain(chosen.into_iter().map(|index| &rest[index]))
            .cloned()
            .collect();
    }
    /// The first rows as they are drawn: with a dragged app at its slot.
    pub(super) fn top(&self, count: usize) -> Vec<&Item> {
        let mut top: Vec<&Item> = self.first.iter().take(count).collect();
        if let Some(Drag {
            item,
            slot: Some(slot),
            ..
        }) = &self.drag
        {
            top.retain(|known| known.id != item.id);
            top.insert((*slot).min(top.len()), item);
            top.truncate(count);
        }
        top
    }
    pub(super) fn item(&self, spot: Spot) -> Option<&Item> {
        match spot {
            Spot::Everything => None,
            Spot::Top(index) => self.first.get(index),
            Spot::All(index) => self.apps.get(index),
            Spot::Recent(index) => self.places.recent.get(index),
            Spot::Place(index) => self.places.folders.get(index),
        }
    }
    /// The letters beside the grid and whether they have apps. The Latin
    /// alphabet is complete, so that a letter keeps its place.
    pub(super) fn letters(&self) -> Vec<(char, bool)> {
        let mut letters: Vec<_> = self
            .letters
            .iter()
            .map(|(letter, _)| (*letter, true))
            .collect();
        if letters
            .iter()
            .any(|(letter, _)| letter.is_ascii_uppercase())
        {
            letters.extend(
                ('A'..='Z')
                    .filter(|letter| !self.letters.iter().any(|(known, _)| known == letter))
                    .map(|letter| (letter, false)),
            );
        }
        letters.sort_by_key(|(letter, _)| (*letter != '#', *letter));
        letters
    }
    /// Everything that can be opened from here, for the shared activation.
    pub(super) fn results(&self) -> Vec<Item> {
        self.apps
            .iter()
            .chain(&self.places.recent)
            .chain(&self.places.folders)
            .cloned()
            .collect()
    }
}

impl State {
    pub(crate) fn has_place(&self, path: &std::path::Path) -> bool {
        self.launcher.places.folders.iter().any(
            |item| matches!(&item.target, Some(search::Target::Folder(known)) if known == path),
        )
    }
    /// Whether the panel shows the launcher rather than results.
    pub(crate) fn launcher_shown(&self) -> bool {
        self.model.query.trim().is_empty()
            && matches!(self.model.category, None | Some(Category::Apps))
            && self.blank_apps()
            && self.alias.is_none()
    }
    /// Whether the launcher has all apps in place of the start.
    pub(super) fn shows_everything(&self) -> bool {
        self.launcher.everything || self.model.category == Some(Category::Apps)
    }
}

impl Shell {
    /// The width between the panel's own margins.
    pub(super) fn launcher_width(&self) -> f32 {
        let joined = self.search.island.map_or(0.0, |island| {
            let (left, right) = island.attachment.insets(f32::from(self.metrics.radius));
            left + right
        });
        self.search.geometry.as_ref().map_or(620.0, |g| g.0.width)
            - joined
            - 2.0 * CARD_OUTER_PADDING
            - CARD_PADDING.x()
    }
    pub(super) fn launcher_layout(&self) -> Layout {
        self.launcher_measure(self.search.shows_everything())
    }
    fn launcher_measure(&self, all: bool) -> Layout {
        let launcher = &self.search.launcher;
        let total = launcher.apps.len();
        let letters = all && total > LETTERS_FROM;
        let width = self.launcher_width() - if letters { LETTERS_WIDTH } else { 0.0 };
        let columns = ((width + GAP) / (scaled(TILE_WIDTH).max(TILE_WIDTH) + GAP))
            .floor()
            .clamp(2.0, 12.0) as usize;
        let apps = if all {
            total
        } else {
            total.min(columns * FIRST_ROWS)
        };
        let mut layout = Layout {
            columns,
            tile: (width - GAP * (columns - 1) as f32) / columns as f32,
            all,
            apps,
            more: apps < total,
            viewport: 0.0,
            recent: launcher.places.recent.len(),
            places: launcher
                .places
                .folders
                .len()
                .min((self.launcher_width() / scaled(74.0).max(74.0)).floor() as usize),
            letters,
            notice: 0.0,
        };
        if all {
            layout.recent = 0;
            layout.places = 0;
        }
        let most = self.search.geometry.as_ref().map_or(760.0, |g| g.0.height);
        let wanted = layout
            .content()
            .max(Layout::pitch())
            .min(ROWS * Layout::pitch());
        for drop in 0..3 {
            if drop == 1 {
                layout.recent = 0;
            } else if drop == 2 {
                layout.places = 0;
            }
            let room = most - Self::launcher_chrome(&layout);
            layout.viewport = room.min(wanted).max(0.0);
            if room >= wanted {
                break;
            }
        }
        if layout.clipped_below(0.0) {
            // Cut through icons, which shows that more follow, not names.
            let rows = layout.viewport / Layout::pitch();
            if rows > 1.5 && !(0.25..0.7).contains(&rows.fract()) {
                layout.viewport = ((rows - 0.45).floor() + 0.45) * Layout::pitch();
            }
        }
        if self
            .search_failure()
            .or(self.search.feedback.as_deref())
            .is_some()
        {
            layout.notice = NOTICE.min(layout.viewport * 0.5);
            layout.viewport -= layout.notice;
        }
        layout
    }
    /// The panel's height apart from the scrolling apps.
    fn launcher_chrome(layout: &Layout) -> f32 {
        let zone = |rows: usize, height: f32| {
            if rows == 0 {
                0.0
            } else {
                SPACING + heading_height() + rows as f32 * height
            }
        };
        2.0 * CARD_OUTER_PADDING
            + CARD_PADDING.y()
            + FIELD_SIZE.tokens().height
            + TOP
            + heading_height()
            + zone(layout.recent.div_ceil(RECENT_COLUMNS), recent_height())
            + zone(usize::from(layout.places > 0), place_height())
    }
    pub(super) fn launcher_height(&self) -> f32 {
        Self::launcher_total(&self.launcher_layout())
    }
    fn launcher_total(layout: &Layout) -> f32 {
        (Self::launcher_chrome(layout) + layout.viewport + layout.notice).ceil()
    }
    /// The height that has room for the start and for all apps.
    pub(super) fn launcher_most(&self) -> f32 {
        Self::launcher_total(&self.launcher_measure(false))
            .max(Self::launcher_total(&self.launcher_measure(true)))
    }
    /// Fills the rows at the start, whose number of apps depends on the width.
    pub(super) fn launcher_choose(&mut self) {
        let count = self.launcher_measure(false).apps;
        let state = &mut self.search;
        let opened: &[String] = if state.preferences.recent {
            &state.preferences.opened
        } else {
            &[]
        };
        state.launcher.choose(count, opened);
    }

    pub(super) fn launcher_rebuild(&mut self) {
        self.search
            .launcher
            .rebuild(&self.search.apps, &self.search.preferences);
        self.launcher_choose();
        let shown = self.search.launcher.at;
        if shown.is_some_and(|spot| {
            spot != Spot::Everything && self.search.launcher.item(spot).is_none()
        }) {
            self.search.launcher.at = None;
        }
    }
    pub(super) fn launcher_read_places(&self) -> Task<ShellMessage> {
        let preferences = self.search.preferences.clone();
        perform(
            async move {
                tokio::task::spawn_blocking(move || places::read(&preferences))
                    .await
                    .unwrap_or_default()
            },
            |places| Message::Launcher(Event::Places(places)),
        )
    }
    /// Shows the start again.
    pub(super) fn launcher_reset(&mut self) {
        self.search.launcher.everything = false;
        self.launcher_rewind();
    }
    /// Goes to the top, with a grid that has not been scrolled.
    pub(super) fn launcher_rewind(&mut self) {
        let launcher = &mut self.search.launcher;
        launcher.at = None;
        launcher.drag = None;
        launcher.offset = 0.0;
        launcher.opening = launcher.opening.wrapping_add(1);
    }
    fn launcher_scroll(&mut self, y: f32, smooth: bool) -> Task<ShellMessage> {
        use iced::widget::operation::{Animation, scroll_to};
        if (y - self.search.launcher.offset).abs() < 0.5 {
            return Task::none();
        }
        self.search.launcher.offset = y;
        scroll_to(
            SCROLL_ID,
            AbsoluteOffset { x: 0.0, y },
            if smooth && !self.tokens().motion.reduced_motion {
                Animation::Smooth
            } else {
                Animation::Instant
            },
        )
    }
    fn launcher_reveal(&mut self, spot: Spot) -> Task<ShellMessage> {
        let layout = self.launcher_layout();
        let Some(y) = layout.spot_y(spot) else {
            return Task::none();
        };
        let offset = self.search.launcher.offset;
        let last = (layout.content() - layout.viewport).max(0.0);
        let to = if y < offset {
            y
        } else if y + Layout::pitch() > offset + layout.viewport {
            y + Layout::pitch() - layout.viewport
        } else {
            return Task::none();
        };
        self.launcher_scroll(to.clamp(0.0, last), false)
    }

    /// Moves with the arrow keys; `None` when the key means nothing here.
    pub(super) fn launcher_key(
        &mut self,
        key: &iced::keyboard::Key,
        modifiers: iced::keyboard::Modifiers,
        repeat: bool,
    ) -> Option<Task<ShellMessage>> {
        use iced::keyboard::{Key, key::Named};
        let Key::Named(key) = key else {
            return None;
        };
        let layout = self.launcher_layout();
        let rows = layout.rows();
        let at = self.search.launcher.at.and_then(|spot| {
            rows.iter().enumerate().find_map(|(row, spots)| {
                spots
                    .iter()
                    .position(|known| *known == spot)
                    .map(|column| (row, column))
            })
        });
        let page = ((layout.viewport / Layout::pitch()).floor() as usize).max(1);
        let to = |row: usize, column: usize| {
            rows.get(row)
                .and_then(|spots| spots.get(column).or_else(|| spots.last()))
                .copied()
        };
        let last = rows.len().checked_sub(1)?;
        // The button for all apps is above the first row.
        let first = usize::from(layout.more && last > 0);
        let next = match (key, at) {
            (Named::ContextMenu, Some(_)) if !repeat => {
                let spot = self.search.launcher.at?;
                let item = self.search.launcher.item(spot)?.clone();
                let id = super::launcher_view::spot_id(spot, Some(&item));
                return Some(self.dock_search_open_menu_for(item, id));
            }
            (Named::F10, Some(_)) if !repeat && modifiers.shift() => {
                let spot = self.search.launcher.at?;
                let item = self.search.launcher.item(spot)?.clone();
                let id = super::launcher_view::spot_id(spot, Some(&item));
                return Some(self.dock_search_open_menu_for(item, id));
            }
            (Named::Enter, Some(_)) if !repeat => {
                if self.search.launcher.at == Some(Spot::Everything) {
                    return Some(self.launcher_event(Event::Everything(true)));
                }
                let item = self.search.launcher.item(self.search.launcher.at?)?;
                let ticket = self.search.model.ticket(item);
                return Some(self.search_message(Message::Activate(ticket)));
            }
            (Named::Enter, _) => return Some(Task::none()),
            (Named::ArrowDown | Named::ArrowRight, None) => to(first, 0),
            (Named::ArrowUp | Named::ArrowLeft, None) => None,
            (Named::ArrowDown, Some((row, column))) => to((row + 1).min(last), column),
            (Named::PageDown, at) => {
                let (row, column) = at.unwrap_or_default();
                to((row + page).min(last), column)
            }
            (Named::PageUp, Some((row, column))) => to(row.saturating_sub(page), column),
            (Named::ArrowUp, Some((row, column))) => {
                row.checked_sub(1).and_then(|row| to(row, column))
            }
            (Named::ArrowRight, Some((row, column))) => {
                rows[row].get(column + 1).copied().or_else(|| {
                    to(
                        (row + 1).min(last),
                        if row == last { usize::MAX } else { 0 },
                    )
                })
            }
            (Named::ArrowLeft, Some((row, column))) => column
                .checked_sub(1)
                .and_then(|column| to(row, column))
                .or_else(|| to(row.saturating_sub(1), if row == 0 { 0 } else { usize::MAX })),
            (Named::Tab, _) => {
                self.launcher_tab(modifiers.shift())?;
                self.search.launcher.at
            }
            _ => return None,
        };
        self.search.launcher.at = next;
        Some(match next {
            Some(spot) => self.launcher_reveal(spot),
            None => Task::none(),
        })
    }
    fn launcher_zones(&self) -> Vec<Option<Spot>> {
        let layout = self.launcher_layout();
        std::iter::once(None)
            .chain(
                [
                    (usize::from(layout.more), Spot::Everything),
                    (
                        layout.apps,
                        if layout.all {
                            Spot::All(0)
                        } else {
                            Spot::Top(0)
                        },
                    ),
                    (layout.recent, Spot::Recent(0)),
                    (layout.places, Spot::Place(0)),
                ]
                .into_iter()
                .filter_map(|(count, spot)| (count > 0).then_some(Some(spot))),
            )
            .collect()
    }
    fn launcher_next_zone(&self, back: bool) -> Option<Option<Spot>> {
        let zones = self.launcher_zones();
        let kind = |spot: Option<Spot>| spot.map(|spot| std::mem::discriminant(&spot));
        let at = zones
            .iter()
            .position(|zone| kind(*zone) == kind(self.search.launcher.at))?;
        let next = if back { at.checked_sub(1)? } else { at + 1 };
        zones.get(next).copied()
    }
    fn launcher_tab(&mut self, back: bool) -> Option<()> {
        self.search.launcher.at = self.launcher_next_zone(back)?;
        Some(())
    }
    /// Whether Tab moves to another part of the launcher; past its ends it
    /// moves the keyboard focus as anywhere else.
    pub(super) fn launcher_takes_tab(
        &self,
        key: &iced::keyboard::Key,
        modifiers: iced::keyboard::Modifiers,
    ) -> bool {
        matches!(
            key,
            iced::keyboard::Key::Named(iced::keyboard::key::Named::Tab)
        ) && !modifiers.control()
            && !modifiers.alt()
            && !modifiers.logo()
            && self.search.launcher_shown()
            && self.launcher_next_zone(modifiers.shift()).is_some()
    }

    /// Whether a press at `point` of the grid may drag the app under it.
    pub(super) fn launcher_grabs(&self, point: Point) -> bool {
        let layout = self.launcher_layout();
        !layout.all && layout.spot_at(point).is_some()
    }
    fn launcher_dragged(&mut self, event: TileDrag) -> Task<ShellMessage> {
        let layout = self.launcher_layout();
        match event {
            TileDrag::Start(from, at) => {
                self.search.launcher.at = None;
                self.search.launcher.drag = layout
                    .spot_at(from)
                    .and_then(|spot| self.search.launcher.item(spot))
                    .cloned()
                    .map(|item| Drag {
                        item,
                        at,
                        slot: layout.slot_at(at),
                    });
            }
            TileDrag::Move(at) => {
                if let Some(drag) = &mut self.search.launcher.drag {
                    drag.at = at;
                    drag.slot = layout.slot_at(at);
                }
            }
            TileDrag::Drop => {
                let launcher = &self.search.launcher;
                let Some(drag) = &launcher.drag else {
                    return Task::none();
                };
                let Some(slot) = drag.slot else {
                    self.search.launcher.drag = None;
                    return Task::none();
                };
                // Apps left of the slot keep their places, so they are pinned too.
                let top = launcher.top(layout.apps);
                let was = launcher.pins
                    - usize::from(
                        launcher
                            .ranked
                            .iter()
                            .take(launcher.pins)
                            .any(|item| item.id == drag.item.id),
                    );
                let keep = (was + 1).max(slot + 1).min(top.len());
                let order: Vec<String> =
                    top.iter().take(keep).map(|item| item.id.clone()).collect();
                return self.launcher_arrange(order);
            }
        }
        Task::none()
    }
    /// Shows the new order at once; the saved setting follows.
    fn launcher_arrange(&mut self, order: Vec<String>) -> Task<ShellMessage> {
        self.search.launcher.drag = None;
        self.launcher_change(Change::ArrangeApps(order))
    }
    fn launcher_change(&mut self, change: Change) -> Task<ShellMessage> {
        if let Err(error) = self.search.preferences.preview(&change) {
            self.notice = Some(error);
            return Task::none();
        }
        self.launcher_rebuild();
        self.save_setting(enzimos_shell::settings::Change::Search(change))
    }

    pub(super) fn launcher_event(&mut self, event: Event) -> Task<ShellMessage> {
        match event {
            Event::Places(places) => {
                if self.search.launcher.places != places {
                    self.search.launcher.places = places;
                    if self.search.launcher_shown() {
                        self.search_recompute();
                    }
                }
                Task::none()
            }
            Event::Everything(all) => {
                if !all && self.search.model.category.is_some() {
                    return self.search_message(Message::Category(None));
                }
                let from = self.search_paint_height();
                self.search.launcher.everything = all;
                self.launcher_rewind();
                self.animate_search_height(from, self.search_surface_size().height);
                iced::widget::operation::focus("quick-search-input")
            }
            Event::Scrolled(offset) => {
                self.search.launcher.offset = offset;
                self.redraw_only = self.search.window;
                Task::none()
            }
            Event::Letter(letter) => {
                let layout = self.launcher_layout();
                let Some(index) = self
                    .search
                    .launcher
                    .letters
                    .iter()
                    .find_map(|(known, index)| (*known == letter).then_some(*index))
                else {
                    return Task::none();
                };
                let y = (index / layout.columns) as f32 * Layout::pitch();
                let last = (layout.content() - layout.viewport).max(0.0);
                Task::batch([
                    self.launcher_scroll(y.min(last), true),
                    iced::widget::operation::focus("quick-search-input"),
                ])
            }
            Event::Drag(event) => self.launcher_dragged(event),
            Event::Pin(id, pinned) => self.launcher_change(Change::Favorite(id, pinned)),
            Event::ClearRecent => {
                self.search.launcher.places.recent.clear();
                self.search_recompute();
                perform(
                    async {
                        let _ = tokio::task::spawn_blocking(
                            enzimos_shell::chooser_places::clear_recent,
                        )
                        .await;
                    },
                    |()| Message::Tick,
                )
            }
            Event::AddPlace => Task::batch([
                self.close_search(),
                Task::perform(places::choose(), |path| {
                    path.map_or_else(
                        || message(Message::Tick),
                        |path| message(Message::Launcher(Event::Place(path, true))),
                    )
                }),
            ]),
            Event::Place(path, shown) => {
                let Some(path) = path.to_str() else {
                    return Task::none();
                };
                let save = self.launcher_change(Change::Place(path.to_owned(), shown));
                Task::batch([save, self.launcher_read_places()])
            }
        }
    }
    /// The letter the top of the viewport is at.
    pub(super) fn launcher_letter(&self, layout: &Layout) -> Option<char> {
        let launcher = &self.search.launcher;
        let below = launcher.offset + Layout::pitch() * 0.5;
        let first = (below / Layout::pitch()).floor() as usize * layout.columns;
        launcher
            .letters
            .iter()
            .rev()
            .find(|(_, start)| *start <= first)
            .map(|(letter, _)| *letter)
    }
}

pub(super) fn event(value: Event) -> ShellMessage {
    message(Message::Launcher(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_rows_have_pins_then_the_last_opened_and_most_used() {
        let app = |name: &str| Item::new(name, Category::Apps, name, "", "", "", None);
        let mut launcher = Launcher {
            ranked: ["pin", "a", "b", "c", "d", "e"].map(app).into(),
            pins: 1,
            ..Launcher::default()
        };
        let mut first = |count, opened: &[&str]| {
            let opened: Vec<String> = opened.iter().map(|id| (*id).to_owned()).collect();
            launcher.choose(count, &opened);
            let ids: Vec<&str> = launcher.first.iter().map(|item| item.id.as_str()).collect();
            ids.join(" ")
        };
        assert_eq!(first(4, &["e", "pin", "gone"]), "pin a b e");
        assert_eq!(first(4, &[]), "pin a b c");
        assert_eq!(first(1, &["e"]), "pin");
    }
}
