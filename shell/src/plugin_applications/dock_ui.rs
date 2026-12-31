use crate::{
    Message, Shell, control_center::TileMenu, dock_motion, resize_chrome, window_settings,
};
use enzui_core::{
    context_menu::InvocationKind,
    menu_model::{CheckState, EntryId, MenuEntryModel, MenuModel},
    semantics::{Role, Semantics},
};
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzimos_shell::{
    dock::{
        self, Action, App, Builtin, Change, Geometry, Group, Indicator, Position, Snapshot, Style,
    },
    search::{AppTarget, Target, WindowTarget},
    settings::QuickAction,
    surface_input::SurfaceInput,
};
use enzui_widgets::context_menu_host::{
    ContextMenuEvent, ContextMenuState, apply_event_restoring, apply_event_restoring_with,
    enz_context_menu_host, enz_optional_point_context_menu_host,
};
use enzui_widgets::{
    context_menu_host::FocusRestoreTarget,
    file_drop::{FileDrop, enz_file_drop_target_with_receipt},
};
use iced::{
    Element, Length, Subscription, Task,
    widget::{column, container, mouse_area, row, space},
    window,
};
use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, Instant},
};

const MENU_WINDOWS: usize = 16;
const MENU_GAP: f32 = 6.0;

fn edge_padding(edge: Position, inset: f32) -> iced::Padding {
    match edge {
        Position::Left => iced::Padding::ZERO.left(inset),
        Position::Right => iced::Padding::ZERO.right(inset),
        Position::Top => iced::Padding::ZERO.top(inset),
        _ => iced::Padding::ZERO.bottom(inset),
    }
}

fn dock_menu_anchor(point: iced::Point, body: iced::Rectangle, edge: Position) -> iced::Point {
    match edge {
        Position::Left => iced::Point::new(body.x + body.width + MENU_GAP, point.y),
        Position::Right => iced::Point::new(body.x - MENU_GAP, point.y),
        Position::Top => iced::Point::new(point.x, body.y + body.height + MENU_GAP),
        _ => iced::Point::new(point.x, body.y - MENU_GAP),
    }
}

struct JoinedDock(enzimos_shell::reveal::FrameJoin);

impl iced::advanced::Widget<Message, iced::Theme, iced::Renderer> for JoinedDock {
    fn size(&self) -> iced::Size<Length> {
        iced::Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        _: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) {
        tree.size = limits.max();
    }

    fn draw(
        &self,
        _: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        _: &iced::Theme,
        _: &iced::advanced::renderer::Style,
        _: iced::advanced::Layout,
        _: iced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        self.0.draw(renderer, *viewport);
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Origin {
    Dock,
    Bar,
}
#[derive(Clone, Debug)]
pub(crate) enum Event {
    Changed,
    Badges(u64, enzimos_shell::launcher_badges::Snapshot, bool),
    Preview(crate::dock_hover::Event),
    Apps(u64, Vec<App>),
    Loaded(u64, Result<Snapshot, String>),
    Prepared(u64, Result<(), String>),
    IconsReady(window::Id),
    Hover(bool),
    Edge(enzimos_shell::commands::EdgeContact),
    /// A native drag entered (`true`) or left one of the dock's drop
    /// targets, named by the second field.
    DragHover(String, bool),
    TouchContact(iced::touch::Finger, bool),
    RestorePointerHover(iced::Point),
    Hide(u64),
    Frame(window::Id, Instant),
    KeyboardReady(window::Id, Result<(), String>),
    /// A press on the dock, from the mouse (`true`) or a finger.
    Press(bool),
    Click(String),
    Launch(String),
    DropFolders(FileDrop),
    DropOnApp(String, FileDrop),
    Reorder(enzui_core::drag::DropRequest),
    Folders(
        enzimos_shell::plugins::service::Owner,
        FileDrop,
        Vec<String>,
        Option<String>,
    ),
    Invoke(String, Origin, ContextMenuEvent),
    Menu(ContextMenuEvent),
    Anchor(u64, Result<iced::Point, String>),
    IconBounds(u64, String, Origin, Option<iced::Rectangle>),
    Done(u64, Result<(), String>),
    PolicyPublished(Result<(), String>),
    /// A menu event of an app in Search, with the widget it belongs to.
    Search(
        Box<enzimos_shell::search::Item>,
        iced::advanced::widget::Id,
        ContextMenuEvent,
    ),
    SearchSaved(Result<(), String>),
}
pub(crate) fn message(event: Event) -> Message {
    Message::Dock(event)
}
pub(crate) struct Entry {
    pub group: Group,
    pub model: MenuModel,
}
pub(crate) struct Menu {
    pub id: String,
    title: String,
    pub origin: Origin,
    pub model: MenuModel,
    pub state: ContextMenuState,
}
struct KeyboardNavigation {
    window: window::Id,
    id: iced::widget::Id,
    previous: Option<WindowTarget>,
}

/// What the dock was last laid out for.
#[derive(Clone, Copy, PartialEq)]
struct Layout {
    bar: enzimos_shell::settings::BarEdge,
    metrics: enzimos_shell::settings::Metrics,
    edges: (u32, u32),
    shares_sidebar: bool,
    beside_sidebar: bool,
}

pub(crate) struct State {
    pub badges: enzimos_shell::launcher_badges::Snapshot,
    pub badges_generation: u64,
    pub claim: Option<crate::plugin_applications::Claim>,
    pub surface_element: Option<(enzimos_shell::plugins::service::Owner, String)>,
    pub synced_owner: Option<(enzimos_shell::plugins::service::Owner, String)>,
    pub request_serial: u64,
    pub writes: std::collections::VecDeque<Change>,
    pub writing: Option<(enzimos_shell::plugins::service::Owner, u64)>,
    pub write_serial: u64,
    pub pending_pin_order: Option<Vec<String>>,
    pub preview: crate::dock_hover::State,
    pub window: Option<window::Id>,
    pub geometry: Option<Geometry>,
    pub snapshot: Option<Snapshot>,
    pub apps: Arc<[App]>,
    pub entries: Vec<Entry>,
    pinned: usize,
    strip: dock_motion::Strip,
    keyboard: Option<KeyboardNavigation>,
    last_click: Option<(String, Instant)>,
    /// The window that had focus when the mouse pressed; the press itself moves focus here.
    pressed_from: Option<WindowTarget>,
    pub bar_scroll: enzui_widgets::scroll_view::ScrollGeometryCell,
    dock_scroll: enzui_widgets::scroll_view::ScrollGeometryCell,
    reveal: dock_motion::Track,
    pub menu: Option<Menu>,
    pub closed: ContextMenuState,
    pub search_model: MenuModel,
    pub preferences: dock::Preferences,
    pub generation: u64,
    pub menu_serial: u64,
    pub action_serial: u64,
    pub busy: bool,
    pub dirty: bool,
    pub apps_busy: bool,
    pub opening: bool,
    /// Whether the dock window has its raster icons; it stays out of view until then.
    pub icons_ready: bool,
    pub hovered: bool,
    pub hover_body: bool,
    pub hover_sensor: bool,
    /// Drop targets a native drag is over; a drag sends no pointer events.
    drag_targets: HashSet<String>,
    touches: HashSet<iced::touch::Finger>,
    touch_cursor: bool,
    pub hide_serial: u64,
    hide_pending: bool,
    settings_open: bool,
    peek_on_ready: bool,
    pub hidden: bool,
    pub fullscreen: bool,
    pub error: Option<String>,
    pending: Option<(String, Origin, InvocationKind)>,
    publishing_policy: bool,
    sent_policy: Option<(
        Geometry,
        dock::Preferences,
        bool,
        bool,
        bool,
        Option<iced::Rectangle>,
    )>,
    layout: Option<Layout>,
    search_saving: bool,
    pub search_offer: Option<Box<enzimos_shell::plugins::store::Record>>,
    pub search_item: Option<(enzimos_shell::search::Item, iced::advanced::widget::Id)>,
    pub search_state: ContextMenuState,
}
impl Default for State {
    fn default() -> Self {
        Self {
            badges: Default::default(),
            badges_generation: 0,
            claim: None,
            surface_element: None,
            synced_owner: None,
            request_serial: 0,
            writes: Default::default(),
            writing: None,
            write_serial: 0,
            pending_pin_order: None,
            preview: Default::default(),
            window: None,
            geometry: None,
            snapshot: None,
            apps: Arc::default(),
            entries: Vec::new(),
            pinned: 0,
            strip: Default::default(),
            keyboard: None,
            last_click: None,
            pressed_from: None,
            bar_scroll: Default::default(),
            dock_scroll: Default::default(),
            reveal: Default::default(),
            menu: None,
            closed: ContextMenuState::closed(),
            search_model: MenuModel::new(vec![
                MenuEntryModel::command("open", tr("shell-open")),
                MenuEntryModel::command("pin", tr("shell-keep-application-in-dock")),
                MenuEntryModel::command("settings", tr("shell-plugin-settings")),
            ]),
            preferences: Default::default(),
            generation: 0,
            menu_serial: 0,
            action_serial: 0,
            busy: false,
            dirty: false,
            apps_busy: false,
            opening: false,
            icons_ready: false,
            hovered: false,
            hover_body: false,
            hover_sensor: false,
            drag_targets: HashSet::new(),
            touches: HashSet::new(),
            touch_cursor: false,
            hide_serial: 0,
            hide_pending: false,
            settings_open: false,
            peek_on_ready: false,
            hidden: false,
            fullscreen: false,
            error: None,
            pending: None,
            publishing_policy: false,
            sent_policy: None,
            layout: None,
            search_saving: false,
            search_offer: None,
            search_item: None,
            search_state: ContextMenuState::closed(),
        }
    }
}

impl State {
    fn animating(&self) -> bool {
        self.reveal.active() || self.strip.active()
    }
}

fn window_indicator<'a>(
    indicator: Indicator,
    count: usize,
    color: iced::Color,
    edge: Position,
    slot: iced::Size,
    spacing: enzui_theme::SpacingScale,
) -> Element<'a, Message> {
    use iced::{Border, Shadow};
    let vertical = matches!(edge, Position::Left | Position::Right);
    let (thickness, span) = match indicator {
        Indicator::Dots | Indicator::Count => (spacing.space3 / 2.0, spacing.space3 / 2.0),
        Indicator::Glow => (
            spacing.space1,
            if count > 1 {
                spacing.lg()
            } else {
                spacing.md()
            },
        ),
        _ => (
            spacing.space1,
            if count > 1 {
                spacing.md()
            } else {
                spacing.space3
            },
        ),
    };
    let mark = || {
        container(space())
            .width(if vertical { thickness } else { span })
            .height(if vertical { span } else { thickness })
            .style(move |_| container::Style {
                background: Some(color.into()),
                border: Border {
                    radius: (thickness / 2.0).into(),
                    ..Default::default()
                },
                shadow: if indicator == Indicator::Glow {
                    Shadow {
                        color,
                        blur_radius: spacing.space3,
                        offset: match edge {
                            Position::Top => iced::Vector::new(0.0, spacing.space1),
                            Position::Left => iced::Vector::new(spacing.space1, 0.0),
                            Position::Right => iced::Vector::new(-spacing.space1, 0.0),
                            _ => iced::Vector::new(0.0, -spacing.space1),
                        },
                    }
                } else {
                    Shadow::default()
                },
                ..Default::default()
            })
            .into()
    };
    let ink: Element<'_, Message> = if indicator == Indicator::Dots && count > 1 {
        let dots = vec![mark(), mark()];
        if vertical {
            column(dots).spacing(spacing.space1).into()
        } else {
            row(dots).spacing(spacing.space1).into()
        }
    } else {
        mark()
    };
    let mark = container(ink)
        .center_x(slot.width)
        .center_y(slot.height)
        .padding(edge_padding(edge, spacing.space1));
    match edge {
        Position::Left => mark.align_left(slot.width),
        Position::Right => mark.align_right(slot.width),
        Position::Top => mark.align_top(slot.height),
        _ => mark.align_bottom(slot.height),
    }
    .into()
}

fn progress_mark(
    percent: u8,
    edge: Position,
    slot: iced::Size,
    track: iced::Color,
    ink: iced::Color,
) -> Element<'static, Message> {
    let line = |height, color| {
        container(space())
            .width(2.0)
            .height(height)
            .style(move |_| container::Style {
                background: Some(iced::Background::Color(color)),
                border: iced::Border::default().rounded(1.0),
                ..Default::default()
            })
    };
    let mut layers = vec![line(14.0, track).into()];
    if percent > 0 {
        layers.push(
            container(line(14.0 * f32::from(percent) / 100.0, ink))
                .align_bottom(14.0)
                .into(),
        );
    }
    let mark = container(iced::widget::stack(layers)).center_y(slot.height);
    match edge {
        Position::Left => mark
            .align_bottom(slot.height)
            .padding(iced::Padding::ZERO.right(3.0).bottom(5.0))
            .align_right(slot.width),
        Position::Right => mark
            .align_bottom(slot.height)
            .padding(iced::Padding::ZERO.left(3.0).bottom(5.0))
            .align_left(slot.width),
        _ => mark
            .padding(iced::Padding::ZERO.left(3.0))
            .align_left(slot.width),
    }
    .into()
}

fn count_label(count: usize) -> String {
    if count > 99 {
        "99+".into()
    } else {
        count.to_string()
    }
}

fn window_count_badge<'a>(
    label: &str,
    size: enzui_widgets::badge::BadgeSizeTokens,
    palette: &enzui_theme::Palette,
    ink: iced::Color,
) -> Element<'a, Message> {
    use enzui_widgets::badge::{BadgeTokens, BadgeTone, enz_badge};
    let fill = palette.filled_color(ink);
    let tokens = BadgeTokens {
        default_bg: fill.color,
        default_fg: fill.text,
        ..BadgeTokens::from_palette(palette)
    };
    enz_badge(label)
        .tone(BadgeTone::Default)
        .size_tokens(size)
        .tokens(tokens)
        .into_element()
}

fn count_corner<'a>(
    pill: Element<'a, Message>,
    edge: Position,
    slot: iced::Size,
    spacing: enzui_theme::SpacingScale,
) -> Element<'a, Message> {
    let corner = container(pill)
        .center_x(slot.width)
        .center_y(slot.height)
        .padding(spacing.space1);
    let corner = if edge == Position::Left {
        corner.align_left(slot.width)
    } else {
        corner.align_right(slot.width)
    };
    if edge == Position::Top {
        corner.align_top(slot.height)
    } else {
        corner.align_bottom(slot.height)
    }
    .into()
}

fn group_icon<'a>(
    group: &'a Group,
    size: f32,
    palette: &enzui_theme::Palette,
    backing: bool,
) -> Element<'a, Message> {
    let glyph = if matches!(group.builtin, Some(Builtin::Action(Action::Applications))) {
        enzimos_shell::brand::mark(size).into_element()
    } else if let Some(image) = &group.image {
        let base = enzimos_shell::app_icons::icon(image, size).into_element(size);
        match group.web_app_badge.as_ref() {
            Some(owner) => enzimos_shell::app_icons::web_app_badged(base, owner.as_deref(), size, palette),
            None => base,
        }
    } else {
        let base = enzui_widgets::icon::enz_icon(&group.icon)
            .size(size)
            .tint(palette.text)
            .into_element();
        match group.web_app_badge.as_ref() {
            Some(owner) => enzimos_shell::app_icons::web_app_badged(base, owner.as_deref(), size, palette),
            None => base,
        }
    };
    if !backing {
        return glyph;
    }
    let style = container::Style {
        background: Some(palette.surface.scale_alpha(0.94).into()),
        border: iced::Border {
            radius: 8.0.into(),
            width: 1.0,
            color: palette.text.scale_alpha(0.28),
        },
        shadow: iced::Shadow {
            color: iced::Color {
                a: 0.48,
                ..palette.shadow
            },
            blur_radius: 4.0,
            offset: iced::Vector::new(0.0, 1.0),
        },
        ..Default::default()
    };
    container(glyph)
        .center(size + 6.0)
        .style(move |_| style)
        .into()
}

fn window_row(window: &dock::Window, snapshot: &Snapshot) -> MenuEntryModel {
    let item =
        MenuEntryModel::command(format!("window:{}", window.target.stable_id), &window.title)
            .check(if window.active {
                CheckState::Checked
            } else {
                CheckState::Unchecked
            });
    if let Some(context) = crate::dock_hover::window_context(window, snapshot) {
        item.description(context)
    } else {
        item
    }
}

/// A desktop-entry action's menu row; its command is `action:<id>`.
pub(crate) fn action_row(action: &enzimos_shell::search::EntryAction) -> MenuEntryModel {
    let row = MenuEntryModel::command(format!("action:{}", action.id), &action.name);
    match action.id.as_str() {
        "new-window" => row.icon("app-window"),
        "new-private-window" | "new-incognito-window" => row.icon("eye-off"),
        "new-tab" => row.icon("plus"),
        _ => row,
    }
}

fn model(group: &Group, p: &dock::Preferences, snapshot: &Snapshot) -> MenuModel {
    if let Some(builtin) = &group.builtin {
        let mut rows = vec![MenuEntryModel::command("open", &group.title)];
        if let Builtin::Folder(uri) = builtin {
            rows.push(MenuEntryModel::command("pin", tr("shell-remove-from-dock")).icon("pin-off"));
            if let Some(index) = p.folders.iter().position(|folder| folder == uri) {
                if index > 0 {
                    rows.push(MenuEntryModel::command("earlier", tr("shell-move-earlier")));
                }
                if index + 1 < p.folders.len() {
                    rows.push(MenuEntryModel::command("later", tr("shell-move-later")));
                }
            }
        }
        rows.push(MenuEntryModel::command("settings", tr("shell-dock-settings")).icon("settings"));
        return MenuModel::new(rows);
    }
    let mut rows = Vec::new();
    rows.extend(
        group
            .windows
            .iter()
            .take(MENU_WINDOWS)
            .map(|window| window_row(window, snapshot)),
    );
    if group.windows.len() > MENU_WINDOWS {
        rows.push(MenuEntryModel::submenu(
            "more-windows",
            tr("shell-dock-more-windows"),
        ));
    }
    if !group.windows.is_empty() {
        rows.push(MenuEntryModel::separator("windows"));
    }
    if let Some(app) = group.app.as_ref() {
        let single_window = !group.windows.is_empty()
            && enzimos_shell::search::catalogue::app_single_main_window(app);
        // An entry's own new-window action replaces the generic launch.
        let own_new_window = group.actions.iter().any(|action| action.id == "new-window");
        if !single_window && (group.windows.is_empty() || !own_new_window) {
            let label = if group.windows.is_empty() {
                tr("shell-open")
            } else if matches!(app, AppTarget::Prepared(id) if id != "enzimos-settings") {
                tr("shell-new-window")
            } else {
                tr("shell-launch-application")
            };
            rows.push(MenuEntryModel::command("new", label).icon("plus"));
        }
        for action in &group.actions {
            if single_window && action.id == "new-window" {
                continue;
            }
            rows.push(action_row(action));
        }
    }
    if group
        .windows
        .iter()
        .any(|w| !w.minimized && w.target.sidebar.is_none())
    {
        rows.push(MenuEntryModel::command("minimize", tr("shell-minimize-windows")).icon("minus"));
    }
    if !group.windows.is_empty() {
        rows.push(MenuEntryModel::command("close", tr("shell-close-all-windows")).icon("x"));
        rows.push(
            MenuEntryModel::command("force-close", tr("shell-force-close")).icon("octagon-x"),
        );
    }
    if group.pinned || (group.app.is_some() && p.pins.len() < 32) {
        if !rows.is_empty() {
            rows.push(MenuEntryModel::separator("pinning"));
        }
        rows.push(
            MenuEntryModel::command(
                "pin",
                if group.pinned {
                    tr("shell-remove-from-dock")
                } else {
                    tr("shell-keep-in-dock")
                },
            )
            .icon(if group.pinned { "pin-off" } else { "pin" }),
        );
    }
    if let Some(index) = p.pins.iter().position(|id| id == &group.id) {
        if index > 0 {
            rows.push(MenuEntryModel::command("earlier", tr("shell-move-earlier")));
        }
        if index + 1 < p.pins.len() {
            rows.push(MenuEntryModel::command("later", tr("shell-move-later")));
        }
    }
    if !rows.is_empty() {
        rows.push(MenuEntryModel::separator("preferences"));
    }
    rows.push(MenuEntryModel::command("settings", tr("shell-dock-settings")).icon("settings"));
    MenuModel::new(rows)
}
/// The folder a search result stands for.
fn folder(item: &enzimos_shell::search::Item) -> Option<&std::path::Path> {
    match &item.target {
        Some(
            Target::Folder(path)
            | Target::File {
                path,
                directory: true,
                ..
            },
        ) => Some(path),
        _ => None,
    }
}
fn has_menu(item: &enzimos_shell::search::Item) -> bool {
    matches!(
        item.target,
        Some(Target::App(_) | Target::Folder(_) | Target::File { .. })
    ) || takes_quick_key(item)
}
/// Whether a quick key can open this.
fn takes_quick_key(item: &enzimos_shell::search::Item) -> bool {
    item.target.is_some()
        && ["app:", "setting:", "action:"]
            .iter()
            .any(|kind| item.id.starts_with(kind))
}

impl Shell {
    fn dock_folder_target<'a>(&self, content: Element<'a, Message>) -> Element<'a, Message> {
        if self.dock_owner().is_none_or(|claim| {
            claim.owner.id != enzimos_shell::plugins::applications::DOCK_PLUGIN
                || self.dock.preferences.folders.len() == dock::MAX_FOLDERS
        }) {
            return content;
        }
        enz_file_drop_target_with_receipt(content, |drop| message(Event::DropFolders(drop)))
            .copy_only(true)
            .on_hover(|hovered| message(Event::DragHover("body".into(), hovered)))
            .into()
    }

    pub(crate) fn dock_sync(&mut self) -> Task<Message> {
        if self.dock.search_item.as_ref().is_some_and(|(item, _)| {
            !self.search.showing
                || !self
                    .search
                    .model
                    .results
                    .iter()
                    .any(|result| result.id == item.id)
        }) {
            self.dock.search_state.close();
            self.dock.search_item = None;
        }
        let defaults = dock::Preferences::default();
        let desired = self
            .dock_owner()
            .map_or(&defaults, |claim| &claim.preferences)
            .effective(self.bar, self.desired_settings.shell_style);
        let owner_changed = match (self.dock.synced_owner.as_ref(), self.dock_owner()) {
            (Some((owner, element)), Some(claim)) => {
                owner != &claim.owner || element != &claim.element
            }
            (None, None) => false,
            _ => true,
        };
        if owner_changed {
            self.dock.synced_owner = self
                .dock_owner()
                .map(|claim| (claim.owner.clone(), claim.element.clone()));
        }
        let shares_sidebar = self.desired_settings.sidebar_enabled
            && desired.shares_sidebar(self.desired_settings.sidebar);
        let layout = Layout {
            bar: self.bar,
            metrics: self.metrics,
            edges: self.desktop_edges(),
            shares_sidebar,
            beside_sidebar: shares_sidebar && self.sidebar_occupied(),
        };
        let sidebar_changed = self
            .dock
            .layout
            .is_some_and(|previous| previous.shares_sidebar != shares_sidebar);
        let layout_changed = self.dock.layout.replace(layout) != Some(layout);
        if !owner_changed && self.dock.preferences == desired {
            if layout_changed && self.dock.preferences.enabled {
                self.dock_reset_placement();
                self.dock_rebuild();
            }
            return if sidebar_changed {
                self.refresh_sidebar(None)
            } else {
                Task::none()
            };
        }
        let previous_pins = &self.dock.preferences.pins;
        let pins_changed = previous_pins != &desired.pins;
        let pin_membership_changed = previous_pins.len() != desired.pins.len()
            || previous_pins.iter().any(|id| !desired.pins.contains(id));
        if !owner_changed && pins_changed && !pin_membership_changed {
            let mut reordered = self.dock.preferences.clone();
            reordered.pins.clone_from(&desired.pins);
            if reordered == desired {
                self.dock.preferences = desired;
                self.dock_rebuild();
                return if sidebar_changed {
                    self.refresh_sidebar(None)
                } else {
                    Task::none()
                };
            }
        }
        let was = self.dock.preferences.enabled;
        self.dock.preferences = desired;
        self.dock.keyboard = None;
        let sidebar = if sidebar_changed {
            self.refresh_sidebar(None)
        } else {
            Task::none()
        };
        self.dock.generation = self.dock.generation.wrapping_add(1);
        if owner_changed || was != self.dock.preferences.enabled {
            self.dock.badges_generation = self.dock.badges_generation.wrapping_add(1);
            self.dock.badges.clear();
            self.dock.settings_open = false;
        }
        self.dock.menu_serial = self.dock.menu_serial.wrapping_add(1);
        self.dock.action_serial = self.dock.action_serial.wrapping_add(1);
        self.dock.search_state.close();
        self.dock.search_item = None;
        self.dock.busy = false;
        self.dock.opening = false;
        self.dock.menu = None;
        self.dock.pending = None;
        self.dock.preview.clear();
        if owner_changed || !self.dock.preferences.hover_previews || !self.dock.preferences.enabled
        {
            self.dock.preview.clear_cache();
        }
        self.dock.hovered = false;
        self.dock.hover_body = false;
        self.dock.hover_sensor = false;
        self.dock.touches.clear();
        let peek = (!was || self.dock.peek_on_ready)
            && self.dock.preferences.enabled
            && self.dock.preferences.position != Position::Bar;
        let keep_peek = was
            && self.dock.preferences.enabled
            && self.dock.preferences.position != Position::Bar
            && self.dock.hide_pending;
        self.dock.peek_on_ready = peek;
        self.dock.hide_pending = peek || keep_peek;
        if !keep_peek {
            self.dock.hide_serial = self.dock.hide_serial.wrapping_add(1);
        }
        self.dock.sent_policy = None;
        self.dock.search_model = MenuModel::new(vec![
            MenuEntryModel::command("open", tr("shell-open")),
            MenuEntryModel::command(
                "pin",
                if self.dock.preferences.enabled {
                    tr("shell-keep-in-dock")
                } else {
                    tr("shell-keep-application-in-dock")
                },
            ),
            MenuEntryModel::command("settings", tr("shell-plugin-settings")),
        ]);
        if !self.dock.preferences.enabled {
            self.dock.strip = Default::default();
            self.dock.touch_cursor = false;
            self.dock.drag_targets.clear();
            self.dock.entries.clear();
            self.dock.pinned = 0;
            self.dock.apps = Arc::default();
            self.dock.snapshot = None;
            self.dock.hidden = true;
            if let Some(id) = self.dock.window.take() {
                self.dock.icons_ready = false;
                if let Some(input) = self.surface_inputs.remove(&id) {
                    input.invalidate();
                }
                return Task::batch([sidebar, window::close(id).chain(self.dock_publish())]);
            }
            return sidebar;
        }
        let reload = if !was || owner_changed || self.dock.apps.is_empty() || pin_membership_changed
        {
            self.dock.apps_busy = false;
            self.dock_load_apps()
        } else {
            self.dock_rebuild();
            self.dock_refresh()
        };
        Task::batch([sidebar, reload])
    }
    pub(crate) fn dock_republish(&mut self) {
        self.dock.sent_policy = None;
    }

    pub(crate) fn dock_publish(&mut self) -> Task<Message> {
        let Some(geometry) = self.dock.geometry.as_ref() else {
            return Task::none();
        };
        if self.dock.publishing_policy
            || (self.dock.preferences.enabled
                && self
                    .dock
                    .window
                    .is_none_or(|id| !self.surface_inputs.contains_key(&id)))
        {
            return Task::none();
        }
        let mut prefs = self.dock.preferences.clone();
        prefs.enabled &= !self.dock.entries.is_empty();
        let hidden = self.dock.hidden;
        let fullscreen = self.dock.fullscreen;
        let menu = self.dock.menu.is_some();
        let preview = self
            .dock
            .preview
            .preview
            .as_ref()
            .map(|preview| preview.bounds);
        if self.dock.sent_policy.as_ref().is_some_and(
            |(old_geometry, old_prefs, old_hidden, old_fullscreen, old_menu, old_preview)| {
                old_geometry == geometry
                    && old_prefs == &prefs
                    && *old_hidden == hidden
                    && *old_fullscreen == fullscreen
                    && *old_menu == menu
                    && *old_preview == preview
            },
        ) {
            return Task::none();
        }
        let geometry = geometry.clone();
        self.dock.publishing_policy = true;
        self.dock.sent_policy = Some((
            geometry.clone(),
            prefs.clone(),
            hidden,
            fullscreen,
            menu,
            preview,
        ));
        let compositor = self.compositor.clone();
        Task::perform(
            async move {
                compositor
                    .dock_policy(&geometry, &prefs, hidden, fullscreen, menu, preview)
                    .await
            },
            |result| message(Event::PolicyPublished(result)),
        )
    }
    pub(crate) fn dock_load_apps(&mut self) -> Task<Message> {
        if !self.dock.preferences.enabled || self.dock.apps_busy {
            return Task::none();
        }
        self.dock.apps_busy = true;
        let generation = self.dock.generation;
        let root = self.root.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    enzimos_shell::search::catalogue::scan(
                        &root,
                        &enzimos_shell::search::catalogue::directories(),
                    )
                    .into_iter()
                    .filter_map(App::from_item)
                    .collect()
                })
                .await
                .unwrap_or_default()
            },
            move |apps| message(Event::Apps(generation, apps)),
        )
    }
    pub(crate) fn dock_refresh(&mut self) -> Task<Message> {
        if !self.dock.preferences.enabled {
            return Task::none();
        }
        if self.dock.busy {
            self.dock.dirty = true;
            return Task::none();
        }
        self.dock.busy = true;
        let generation = self.dock.generation;
        let compositor = self.compositor.clone();
        let apps = std::sync::Arc::clone(&self.dock.apps);
        let preferences = self.dock.preferences.clone();
        let icon = dock::Slots::new(&preferences, self.metrics, self.dock_beside_sidebar()).icon;
        Task::perform(
            async move {
                let snapshot = compositor.dock_snapshot(&apps).await?;
                tokio::task::spawn_blocking(move || {
                    use enzimos_shell::app_icons;
                    app_icons::set_scale(&snapshot.output, snapshot.scale);
                    // Finds the icons here, so that drawing the dock doesn't.
                    let groups = dock::groups(
                        &preferences,
                        &apps,
                        &snapshot.windows,
                        snapshot.desktop,
                        icon,
                        snapshot.scale,
                    );
                    app_icons::read_files(
                        groups.iter().filter_map(|group| group.image.as_ref()),
                        icon,
                    );
                    app_icons::read_windows(
                        snapshot.windows.iter().map(|window| window.class.as_str()),
                    );
                    snapshot
                })
                .await
                .map_err(|error| error.to_string())
            },
            move |result| message(Event::Loaded(generation, result)),
        )
    }
    fn dock_reset_placement(&mut self) {
        self.dock.preview.clear();
        self.dock.menu = None;
        self.dock.pending = None;
        self.dock.keyboard = None;
        self.dock.menu_serial = self.dock.menu_serial.wrapping_add(1);
        self.dock.hovered = false;
        self.dock.hover_body = false;
        self.dock.hover_sensor = false;
        self.dock.touches.clear();
        if !self.dock.peek_on_ready {
            self.dock.hide_pending = false;
            self.dock.hide_serial = self.dock.hide_serial.wrapping_add(1);
        }
    }

    pub(crate) fn dock_rebuild(&mut self) {
        let Some(snapshot) = self.dock.snapshot.as_ref() else {
            return;
        };
        let p = &self.dock.preferences;
        let shares_sidebar = self.dock_beside_sidebar();
        let slots = dock::Slots::new(p, self.metrics, shares_sidebar);
        let groups = dock::groups(
            p,
            &self.dock.apps,
            &snapshot.windows,
            snapshot.desktop,
            slots.icon,
            snapshot.scale,
        );
        self.dock.entries = groups
            .into_iter()
            .map(|group| Entry {
                model: model(&group, p, snapshot),
                group,
            })
            .collect();
        self.dock
            .preview
            .update_windows(&self.dock.entries, snapshot.screen);
        let pinned = self
            .dock
            .entries
            .iter()
            .take_while(|entry| entry.group.pinned && entry.group.builtin.is_none())
            .count();
        self.dock.pinned = pinned;
        let divider = pinned > 0
            && self
                .dock
                .entries
                .get(pinned)
                .is_some_and(|entry| !entry.group.windows.is_empty());
        let span =
            slots.span(self.dock.entries.len()) + f32::from(divider) * slots.separator_span();
        let mut geometry = dock::geometry(
            p,
            span,
            snapshot.screen,
            self.bar,
            self.metrics,
            self.desktop_edges(),
            shares_sidebar,
        );
        let viewport = if geometry.vertical {
            geometry.body.height - 2.0 * geometry.padding[0]
        } else {
            geometry.body.width - 2.0 * geometry.padding[1]
        };
        let divider = divider && (p.position == Position::Bar || span <= viewport);
        let motion = self.tokens().motion;
        let motion = motion.with_reduced_motion(
            motion.reduced_motion
                || p.position == Position::Bar
                || self.dock.geometry.is_none()
                || self.dock.hidden,
        );
        let now = Instant::now();
        self.dock.strip.sync(
            self.dock.entries[pinned..].iter().map(|entry| &entry.group),
            &p.pins,
            divider,
            now,
            motion,
        );
        geometry.output.clone_from(&snapshot.output);
        geometry.output_id = snapshot.output_id;
        geometry.desktop = snapshot.desktop;
        for (index, entry) in self.dock.entries.iter().enumerate() {
            let split = f32::from(divider && index >= pinned) * slots.separator_span();
            let slot = geometry.slot(
                index as f32 * (slots.target + slots.spacing) + split,
                slots.target,
            );
            for window in &entry.group.windows {
                if !geometry
                    .icons
                    .iter()
                    .any(|(class, _)| *class == window.class)
                {
                    geometry.icons.push((window.class.clone(), slot));
                }
            }
        }
        self.dock.fullscreen = dock::fullscreen(&geometry, &snapshot.windows);
        let empty = self.dock.entries.is_empty();
        if self.dock.fullscreen || empty {
            self.dock.keyboard = None;
            self.dock.preview.clear();
            self.dock.menu = None;
            self.dock.pending = None;
            self.dock.menu_serial = self.dock.menu_serial.wrapping_add(1);
            self.dock.hovered = false;
            self.dock.hover_body = false;
            self.dock.hover_sensor = false;
            self.dock.touches.clear();
            if !self.dock.peek_on_ready {
                self.dock.hide_pending = false;
                self.dock.hide_serial = self.dock.hide_serial.wrapping_add(1);
            }
        }
        self.dock.hidden = empty
            || self.dock.fullscreen
            || (dock::obscured(p, &geometry, &snapshot.windows)
                && !self.dock.settings_open
                && !self.dock.hovered
                && !self.dock.hide_pending
                && !self.dock.peek_on_ready
                && self.dock.menu.is_none()
                && self.dock.keyboard.is_none()
                && self.dock.preview.preview.is_none());
        self.dock.geometry = Some(geometry);
    }
    pub(crate) fn dock_sync_reveal(&mut self) {
        let detached = self.dock.preferences.position != Position::Bar;
        let visible = self.dock.preferences.enabled
            && detached
            && !self.dock.hidden
            && (self.dock.icons_ready || !detached)
            && !self.dock.entries.is_empty();
        let motion = self.tokens().motion;
        self.dock.reveal.retarget(
            f32::from(visible),
            Instant::now(),
            motion.with_reduced_motion(
                motion.reduced_motion
                    || self.dock.fullscreen
                    || self.dock.keyboard.is_some()
                    || !detached
                    || self.dock.window.is_none(),
            ),
            enzui_theme::MotionToken::Normal,
        );
    }

    /// Uploads raster icons before reveal because image decoding runs asynchronously.
    pub(crate) fn dock_load_icons(&self, id: window::Id) -> Task<Message> {
        let uploads: Vec<_> = self
            .dock
            .entries
            .iter()
            .filter_map(|entry| entry.group.image.as_deref())
            .filter(|path| {
                !path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
            })
            .map(|path| {
                iced_runtime::image::allocate_in(id, iced::widget::image::Handle::from_path(path))
                    .discard::<Message>()
            })
            .collect();
        Task::batch(uploads).chain(Task::done(message(Event::IconsReady(id))))
    }

    fn first_dock_focus(&self) -> Option<iced::widget::Id> {
        self.dock
            .entries
            .iter()
            .find(|entry| {
                entry.group.builtin.is_some()
                    || entry.group.app.is_some()
                    || !entry.group.windows.is_empty()
            })
            .map(|entry| format!("dock-app-{}", entry.group.id).into())
    }

    pub(crate) fn dock_focus_keyboard(&mut self) -> Task<Message> {
        if !self.dock_active()
            || self.dock.fullscreen
            || self.dock.menu.is_some()
            || self.dock.keyboard.is_some()
        {
            return Task::none();
        }
        let in_bar = self.dock.preferences.position == Position::Bar;
        let (Some(window), Some(id)) = (
            if in_bar {
                Some(self.panel)
            } else {
                self.dock.window
            },
            self.first_dock_focus(),
        ) else {
            return Task::none();
        };
        let previous = self.dock.snapshot.as_ref().and_then(|snapshot| {
            snapshot
                .windows
                .iter()
                .find(|window| window.active)
                .map(|w| w.target.clone())
        });
        self.dock.keyboard = Some(KeyboardNavigation {
            window,
            id,
            previous,
        });
        self.dock.pressed_from = None;
        self.dock.preview.clear();
        self.dock.hidden = false;
        let compositor = self.compositor.clone();
        Task::perform(
            async move {
                if in_bar {
                    compositor.focus_desktop_bar().await
                } else {
                    compositor.focus_dock().await
                }
            },
            move |result| message(Event::KeyboardReady(window, result)),
        )
    }

    pub(crate) fn dock_end_keyboard(
        &mut self,
        window: window::Id,
        restore: bool,
    ) -> Option<Task<Message>> {
        if !self
            .dock
            .keyboard
            .as_ref()
            .is_some_and(|nav| nav.window == window)
        {
            return None;
        }
        let nav = self.dock.keyboard.take()?;
        self.dock_rebuild();
        Some(match nav.previous {
            Some(target) if restore => self.dock_windows(vec![target], "focus"),
            _ => Task::none(),
        })
    }

    pub(crate) fn dock_subscription(&self) -> Subscription<Message> {
        if !self.dock.preferences.enabled {
            return Subscription::none();
        }
        use iced_runtime::futures::subscription;
        let generation = self.dock.badges_generation;
        let mut animation = Subscription::none();
        if let Some(target) = self.dock.window
            && self.dock.preferences.position != Position::Bar
            && self.dock.animating()
        {
            animation = subscription::filter_map_with_interest(
                ("dock-motion", target),
                iced::event::Interest::REDRAWS,
                move |event| match event {
                    subscription::Event::Interaction {
                        window,
                        event: iced::Event::Window(window::Event::RedrawRequested(at)),
                        ..
                    } if window == target => Some(message(Event::Frame(window, at))),
                    _ => None,
                },
            );
        }
        let restore_pointer = self.dock.touch_cursor && self.dock.touches.is_empty();
        let touch = if let Some(target) = self.dock.window
            && self.dock.preferences.position != Position::Bar
            && matches!(
                self.dock.preferences.visibility,
                dock::Visibility::Always | dock::Visibility::Overlap
            ) {
            subscription::filter_map_with_interest(
                ("dock-touch", target, restore_pointer),
                iced::event::Interest::POINTER,
                move |event| match event {
                    subscription::Event::Interaction {
                        window,
                        event: iced::Event::Touch(event),
                        ..
                    } if window == target => match event {
                        iced::touch::Event::FingerPressed { id, .. } => {
                            Some(message(Event::TouchContact(id, true)))
                        }
                        iced::touch::Event::FingerLifted { id, .. }
                        | iced::touch::Event::FingerLost { id, .. } => {
                            Some(message(Event::TouchContact(id, false)))
                        }
                        _ => None,
                    },
                    subscription::Event::Interaction {
                        window,
                        event: iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }),
                        ..
                    } if window == target && restore_pointer => {
                        Some(message(Event::RestorePointerHover(position)))
                    }
                    _ => None,
                },
            )
        } else {
            Subscription::none()
        };
        let pressed_in = if self.dock.preferences.position == Position::Bar {
            Some(self.panel)
        } else {
            self.dock.window
        };
        let press = pressed_in.map_or_else(Subscription::none, |target| {
            subscription::filter_map_with_interest(
                ("dock-press", target),
                iced::event::Interest::POINTER,
                move |event| {
                    let subscription::Event::Interaction { window, event, .. } = event else {
                        return None;
                    };
                    let mouse = match event {
                        iced::Event::Mouse(iced::mouse::Event::ButtonPressed(_)) => true,
                        iced::Event::Touch(iced::touch::Event::FingerPressed { .. }) => false,
                        _ => return None,
                    };
                    (window == target).then(|| message(Event::Press(mouse)))
                },
            )
        });
        Subscription::batch([
            animation,
            touch,
            press,
            enzimos_shell::launcher_badges::subscription(generation)
                .map(|(generation, badges, open)| message(Event::Badges(generation, badges, open))),
            self.compositor
                .focus_changes()
                .map(|()| message(Event::Changed)),
            self.compositor
                .dock_changes()
                .map(|()| message(Event::Changed)),
        ])
    }
    fn dock_maybe_start_peek(&mut self) -> Task<Message> {
        if self.dock.peek_on_ready
            && self.dock.window.is_some()
            && self.dock.icons_ready
            && !self.dock.entries.is_empty()
            && !self.dock.fullscreen
        {
            self.dock.peek_on_ready = false;
            self.dock.hidden = false;
            self.dock_sync_reveal();
            return self.dock_hide_after(Duration::from_millis(2500));
        }
        Task::none()
    }
    fn dock_hide_after(&mut self, delay: Duration) -> Task<Message> {
        self.dock.hide_pending = true;
        self.dock.hide_serial = self.dock.hide_serial.wrapping_add(1);
        let serial = self.dock.hide_serial;
        Task::perform(async move { tokio::time::sleep(delay).await }, move |()| {
            message(Event::Hide(serial))
        })
    }
    fn dock_pointer_hover(&mut self) -> Task<Message> {
        self.dock.hovered =
            self.dock.hover_body || self.dock.hover_sensor || !self.dock.drag_targets.is_empty();
        if self.dock.hovered {
            self.dock.hide_pending = false;
            self.dock.hide_serial = self.dock.hide_serial.wrapping_add(1);
            self.dock.hidden = false;
            Task::none()
        } else {
            self.dock_hide_after(Duration::from_millis(400))
        }
    }
    pub(crate) fn dock_event(&mut self, event: Event) -> Task<Message> {
        if !self.dock_active()
            && matches!(
                &event,
                Event::Click(_)
                    | Event::Launch(_)
                    | Event::Invoke(..)
                    | Event::DropFolders(_)
                    | Event::DropOnApp(..)
                    | Event::Reorder(_)
                    | Event::Folders(..)
            )
        {
            return Task::none();
        }
        match event {
            Event::Frame(id, at) => {
                if self.dock.window == Some(id)
                    && self.dock.preferences.position != Position::Bar
                    && self.dock.animating()
                {
                    self.dock.strip.advance(at);
                    self.dock.reveal.advance(at);
                    self.redraw_only = Some(id);
                } else {
                    self.quiet = true;
                }
                Task::none()
            }
            Event::KeyboardReady(window, result) => {
                let Some(nav) = self
                    .dock
                    .keyboard
                    .as_ref()
                    .filter(|nav| nav.window == window)
                else {
                    return Task::none();
                };
                match result {
                    Ok(()) => {
                        use enzui_core::focus;
                        let id = nav.id.clone();
                        window::run(window, |handle| {
                            focus::set_modality_for(
                                focus::window_key(handle),
                                focus::InputModality::Keyboard,
                            );
                        })
                        .then(move |()| {
                            iced_runtime::task::widget_in(
                                window,
                                focus::focus_and_reveal_id(id.clone()),
                            )
                        })
                    }
                    Err(error) => {
                        self.dock.error = Some(error);
                        self.dock_end_keyboard(window, false)
                            .unwrap_or_else(Task::none)
                    }
                }
            }
            Event::Press(mouse) => {
                self.dock.pressed_from = self
                    .dock
                    .snapshot
                    .as_ref()
                    .filter(|_| mouse)
                    .and_then(|snapshot| snapshot.windows.iter().find(|w| w.active))
                    .map(|window| window.target.clone());
                Task::none()
            }
            Event::Preview(event) => self.dock_preview_event(event),
            Event::Changed => self.dock_refresh(),
            Event::Badges(generation, badges, open) => {
                if self.dock_active() && generation == self.dock.badges_generation {
                    self.dock.badges = badges;
                    if self.dock.settings_open != open {
                        self.dock.settings_open = open;
                        self.dock_rebuild();
                    }
                }
                Task::none()
            }
            Event::Apps(generation, apps) => {
                if generation != self.dock.generation {
                    return Task::none();
                }
                self.dock.apps_busy = false;
                self.dock.apps = apps.into();
                self.dock_refresh()
            }
            Event::Loaded(generation, result) => {
                if generation != self.dock.generation {
                    return Task::none();
                }
                self.dock.busy = false;
                match result {
                    Ok(snapshot) => {
                        if self.dock.snapshot.as_ref().is_some_and(|old| {
                            old.output_id != snapshot.output_id
                                || old.output != snapshot.output
                                || old.screen != snapshot.screen
                                || old.scale != snapshot.scale
                        }) {
                            self.dock_reset_placement();
                            self.dock.preview.clear_cache();
                        }
                        self.dock.snapshot = Some(snapshot);
                    }
                    Err(error) => {
                        self.dock.error = Some(error);
                        return Task::none();
                    }
                }
                let old_screen = self.dock.geometry.as_ref().map(|g| g.screen);
                self.dock_rebuild();
                let mut tasks = Vec::new();
                if self.dock.window.is_none() && !self.dock.opening {
                    let Some(snapshot) = self.dock.snapshot.clone() else {
                        return Task::none();
                    };
                    self.dock.opening = true;
                    let compositor = self.compositor.clone();
                    tasks.push(Task::perform(
                        async move { compositor.prepare_dock(&snapshot).await },
                        move |result| message(Event::Prepared(generation, result)),
                    ));
                } else if let (Some(id), Some(geometry)) =
                    (self.dock.window, self.dock.geometry.clone())
                {
                    let resize = if old_screen == Some(geometry.screen) {
                        Task::none()
                    } else {
                        resize_chrome(id, geometry.screen)
                    };
                    let compositor = self.compositor.clone();
                    tasks.push(resize.chain(Task::perform(
                        async move { compositor.place_dock(&geometry).await },
                        |r| message(Event::Done(0, r)),
                    )));
                }
                if std::mem::take(&mut self.dock.dirty) {
                    tasks.push(self.dock_refresh());
                }
                tasks.push(self.dock_maybe_start_peek());
                Task::batch(tasks)
            }
            Event::Prepared(generation, result) => {
                if generation != self.dock.generation || !self.dock.preferences.enabled {
                    return Task::none();
                }
                self.dock.opening = false;
                if let Err(error) = result {
                    if self.dock.error.as_ref() != Some(&error) {
                        eprintln!("enzimos-shell dock: {error}");
                    }
                    self.notice = Some(error.clone());
                    self.dock.error = Some(error);
                    return Task::none();
                }
                if self.dock.window.is_some() {
                    return Task::none();
                }
                let size = self
                    .dock
                    .geometry
                    .as_ref()
                    .map_or(iced::Size::new(1440.0, 900.0), |g| g.screen);
                let (id, open) =
                    window::open(window_settings("dev.enzim.Dock", size.width, size.height));
                self.dock.window = Some(id);
                self.dock.icons_ready = false;
                open.map(Message::Opened)
            }
            Event::IconsReady(id) => {
                if self.dock.window == Some(id) && !self.dock.icons_ready {
                    self.dock.icons_ready = true;
                    self.dock_sync_reveal();
                    return self.dock_maybe_start_peek();
                }
                Task::none()
            }
            Event::Hover(hovered) => {
                if self.dock.touch_cursor || (self.dock.fullscreen && self.dock.menu.is_none()) {
                    return Task::none();
                }
                if self.dock.hover_body == hovered {
                    return Task::none();
                }
                self.dock.hover_body = hovered;
                self.dock_pointer_hover()
            }
            Event::Edge(contact) => {
                use enzimos_shell::commands::EdgeContact;
                if !self.dock_active() || self.dock.fullscreen {
                    return Task::none();
                }
                if contact == EdgeContact::Tap {
                    self.dock.hidden = false;
                    return self.dock_hide_after(Duration::from_millis(1600));
                }
                let sensor = contact == EdgeContact::Enter;
                if self.dock.hover_sensor == sensor {
                    return Task::none();
                }
                self.dock.hover_sensor = sensor;
                self.dock_pointer_hover()
            }
            Event::DragHover(target, hovered) => {
                if hovered {
                    let _ = self.dock.drag_targets.insert(target);
                } else {
                    let _ = self.dock.drag_targets.remove(&target);
                }
                if self.dock.fullscreen && self.dock.menu.is_none() {
                    return Task::none();
                }
                self.dock_pointer_hover()
            }
            Event::RestorePointerHover(point) => {
                let Some(geometry) = self.dock.geometry.as_ref() else {
                    return Task::none();
                };
                if !self.dock.touch_cursor || !self.dock.touches.is_empty() || self.dock.fullscreen
                {
                    return Task::none();
                }
                self.dock.touch_cursor = false;
                self.dock.hover_body = !self.dock.hidden && geometry.body.contains(point);
                self.dock.hover_sensor = geometry.sensor.contains(point);
                self.dock_pointer_hover()
            }
            Event::TouchContact(id, pressed) => {
                if self.dock.fullscreen {
                    return Task::none();
                }
                if pressed {
                    // Iced retains the touch location as its cursor until real pointer motion.
                    self.dock.touch_cursor = true;
                    self.dock.touches.insert(id);
                    self.dock.hovered = true;
                    self.dock.hidden = false;
                    self.dock.hide_pending = false;
                    self.dock.hide_serial = self.dock.hide_serial.wrapping_add(1);
                    return Task::none();
                }
                if !self.dock.touches.remove(&id) || !self.dock.touches.is_empty() {
                    return Task::none();
                }
                self.dock.hover_body = false;
                self.dock.hover_sensor = false;
                self.dock.hovered = false;
                self.dock_hide_after(Duration::from_millis(1600))
            }
            Event::Hide(serial) => {
                if serial == self.dock.hide_serial {
                    self.dock.hide_pending = false;
                    self.dock_rebuild();
                }
                Task::none()
            }
            Event::Reorder(mut request) => {
                self.dock.preview.clear();
                let mut preview = self.dock.preferences.clone();
                if let Some(order) = &self.dock.pending_pin_order {
                    preview.pins.clone_from(order);
                }
                if self.dock.pinned != preview.pins.len() {
                    let visible = &self.dock.entries[..self.dock.pinned];
                    let slot = preview
                        .pins
                        .iter()
                        .enumerate()
                        .filter(|(_, pin)| visible.iter().any(|entry| &entry.group.id == *pin))
                        .nth(request.slot.index())
                        .map_or(preview.pins.len(), |(index, _)| index);
                    request.slot = enzui_core::drag::InsertionSlot(slot);
                }
                let change = Change::ReorderPins(request);
                if preview.apply(&change).is_ok() {
                    // Keep the drop position while the delegated store writes the order.
                    self.dock.pending_pin_order = Some(preview.pins);
                }
                self.dock_save(change)
            }
            Event::DropOnApp(id, drop) => self.dock_file_drop(drop, Some(id)),
            Event::DropFolders(drop) => self.dock_file_drop(drop, None),
            Event::Folders(owner, drop, folders, app) => {
                if self.dock_owner().is_none_or(|claim| claim.owner != owner) {
                    return Task::none();
                }
                if !folders.is_empty() && (app.is_none() || folders.len() == drop.paths().len()) {
                    drop.finish();
                    return self.dock_save(Change::PinFolders(folders));
                }
                app.map_or_else(Task::none, |id| self.dock_open_files(&id, drop))
            }
            Event::Click(id) => {
                let Some(entry) = self.dock.entries.iter().find(|e| e.group.id == id) else {
                    return Task::none();
                };
                let group = entry.group.clone();
                let pressed_from = self.dock.pressed_from.take();
                let now = Instant::now();
                let interval = enzui_core::desktop_settings::input().double_click_time;
                let repeated = self
                    .dock
                    .last_click
                    .replace((id.clone(), now))
                    .is_some_and(|(last, at)| last == id && now.duration_since(at) <= interval);
                if let Some(builtin) = group.builtin {
                    return self.dock_builtin(builtin);
                }
                let sole = self
                    .dock
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| dock::sole_window(&group, &snapshot.windows));
                if let Some(window) = sole {
                    // The second press of a double click undoes a minimize and never causes one.
                    let minimize = !repeated
                        && pressed_from
                            .is_some_and(|from| group.windows.iter().any(|w| w.target == from));
                    let action = if minimize { "minimize" } else { "activate" };
                    return self.dock_windows(vec![window.target.clone()], action);
                }
                if group.windows.len() > 1 {
                    let origin = if self.dock.preferences.position == Position::Bar {
                        Origin::Bar
                    } else {
                        Origin::Dock
                    };
                    let window = match origin {
                        Origin::Bar => Some(self.panel),
                        Origin::Dock => self.dock.window,
                    };
                    let Some(window) = window else {
                        return Task::none();
                    };
                    self.dock.menu_serial = self.dock.menu_serial.wrapping_add(1);
                    let serial = self.dock.menu_serial;
                    return enzimos_shell::widget_bounds::bounds(window, format!("dock-app-{id}"))
                        .map(move |bounds| {
                            message(Event::IconBounds(serial, id.clone(), origin, bounds))
                        });
                }
                if let Some(window) = group.windows.first() {
                    return self.dock_windows(vec![window.target.clone()], "focus");
                }
                self.dock_launch(group.app, false)
            }
            Event::Launch(id) => {
                let Some(app) = self
                    .dock
                    .entries
                    .iter()
                    .find(|e| e.group.id == id)
                    .and_then(|entry| entry.group.app.clone())
                else {
                    return Task::none();
                };
                self.dock.preview.clear();
                self.dock_launch(Some(app), true)
            }
            Event::IconBounds(serial, id, origin, Some(bounds))
                if serial == self.dock.menu_serial =>
            {
                self.dock_open_menu(
                    id,
                    origin,
                    InvocationKind::Keyboard(enzui_core::context_menu::Rect::new(
                        bounds.x,
                        bounds.y,
                        bounds.width,
                        bounds.height,
                    )),
                )
            }
            Event::IconBounds(..) => Task::none(),
            Event::Invoke(id, origin, ContextMenuEvent::Invoked(invocation)) => {
                self.dock_open_menu(id, origin, invocation)
            }
            Event::Invoke(..) => Task::none(),
            Event::Anchor(serial, result) => {
                if serial != self.dock.menu_serial {
                    return Task::none();
                }
                let Some((id, origin, _)) = self.dock.pending.take() else {
                    return Task::none();
                };
                let Ok(point) = result else {
                    self.dock.error = result.err();
                    return Task::none();
                };
                let Some(entry) = self.dock.entries.iter().find(|e| e.group.id == id) else {
                    return Task::none();
                };
                let Some(geometry) = self.dock.geometry.as_ref() else {
                    return Task::none();
                };
                let (body, edge) = match (origin, self.bar) {
                    (Origin::Dock, _) => (geometry.body, self.dock.preferences.position),
                    (Origin::Bar, enzimos_shell::settings::BarEdge::Top) => (
                        iced::Rectangle {
                            height: f32::from(self.metrics.bar_band()),
                            ..iced::Rectangle::default()
                        },
                        Position::Top,
                    ),
                    (Origin::Bar, enzimos_shell::settings::BarEdge::Bottom) => (
                        iced::Rectangle {
                            y: geometry.screen.height - f32::from(self.metrics.bar_band()),
                            ..iced::Rectangle::default()
                        },
                        Position::Bottom,
                    ),
                };
                let point = dock_menu_anchor(point, body, edge);
                let mut state = ContextMenuState::closed();
                state.open_with_restore(
                    InvocationKind::Pointer(enzui_core::context_menu::Point::new(point.x, point.y)),
                    FocusRestoreTarget::Widget(iced::advanced::widget::Id::from(format!(
                        "dock-app-{id}"
                    ))),
                );
                let mut model = entry.model.clone();
                if let Some(layout) = TileMenu::rows(self, QuickAction::Tiling) {
                    let mut rows = model.entries().to_vec();
                    rows.insert(
                        rows.len() - 1,
                        MenuEntryModel::submenu("layout", tr("shell-desktop-window-layout")),
                    );
                    model = MenuModel::new(rows).with_submenu("layout", layout);
                }
                if let Some(snapshot) = self.dock.snapshot.as_ref()
                    && entry.group.windows.len() > MENU_WINDOWS
                {
                    let windows = entry.group.windows[MENU_WINDOWS..]
                        .iter()
                        .map(|window| window_row(window, snapshot))
                        .collect();
                    model = model.with_submenu("more-windows", MenuModel::new(windows));
                }
                self.dock.menu = Some(Menu {
                    id,
                    title: entry.group.title.clone(),
                    origin,
                    model,
                    state,
                });
                self.dock.hidden = false;
                let compositor = self.compositor.clone();
                Task::perform(async move { compositor.focus_dock().await }, move |r| {
                    message(Event::Done(0, r))
                })
            }
            Event::Menu(event) => {
                let Some(menu) = self.dock.menu.as_mut() else {
                    return Task::none();
                };
                let id = menu.id.clone();
                let origin = menu.origin;
                let submenus = menu.model.clone();
                let update = apply_event_restoring_with::<Message>(
                    &mut menu.model,
                    &mut menu.state,
                    &event,
                    &|_, parent: &EntryId| submenus.submenu(parent).cloned(),
                );
                let activated = update.activated().cloned();
                let closed = !menu.state.is_open();
                if closed {
                    self.dock.menu = None;
                    self.dock.menu_serial = self.dock.menu_serial.wrapping_add(1);
                    self.dock_rebuild();
                }
                let action = activated.map_or_else(Task::none, |entry| {
                    if let Some(message) = TileMenu::message(self, QuickAction::Tiling, &entry) {
                        self.update(message)
                    } else {
                        self.dock_menu_action(&id, entry.as_str())
                    }
                });
                let action = if closed && matches!(origin, Origin::Bar) {
                    let compositor = self.compositor.clone();
                    action.chain(Task::perform(
                        async move { compositor.restore_bar_from_dock().await },
                        |r| message(Event::Done(0, r)),
                    ))
                } else {
                    action
                };
                update.finish(action)
            }
            Event::PolicyPublished(result) => {
                self.dock.publishing_policy = false;
                self.quiet = true;
                if let Err(error) = result {
                    eprintln!("enzimos-shell dock: {error}");
                }
                Task::none()
            }
            Event::Done(serial, result) => {
                if serial != 0 && serial != self.dock.action_serial {
                    return Task::none();
                }
                let error = result.err();
                self.quiet = serial == 0 && self.dock.error == error;
                self.dock.error = error;
                if let Some(error) = &self.dock.error {
                    eprintln!("enzimos-shell dock: {error}");
                    if serial != 0 {
                        self.notice = Some(error.clone());
                    }
                }
                if serial == 0 {
                    Task::none()
                } else {
                    self.dock_refresh()
                }
            }
            Event::Search(item, id, event) => self.dock_search_menu(*item, id, event),
            Event::SearchSaved(result) => {
                self.dock.search_saving = false;
                match result {
                    Ok(()) => {
                        self.plugin_command(enzimos_shell::plugins::service::Command::Refresh);
                    }
                    Err(error) => self.notice = Some(error),
                }
                Task::none()
            }
        }
    }
    fn dock_open_menu(
        &mut self,
        id: String,
        origin: Origin,
        invocation: InvocationKind,
    ) -> Task<Message> {
        self.dock.preview.clear();
        self.dock.menu_serial = self.dock.menu_serial.wrapping_add(1);
        let serial = self.dock.menu_serial;
        self.dock.pending = Some((id, origin, invocation));
        let compositor = self.compositor.clone();
        let class = match origin {
            Origin::Dock => "dev.enzim.Dock",
            Origin::Bar => "dev.enzim.Desktop",
        };
        Task::perform(
            async move { compositor.dock_menu_point(class, invocation).await },
            move |point| message(Event::Anchor(serial, point)),
        )
    }
    fn dock_file_drop(&mut self, drop: FileDrop, app: Option<String>) -> Task<Message> {
        if drop.is_temporary() {
            return Task::none();
        }
        let Some(claim) = self.dock_owner() else {
            return Task::none();
        };
        if claim.owner.id != enzimos_shell::plugins::applications::DOCK_PLUGIN
            || self.dock.preferences.folders.len() == dock::MAX_FOLDERS
        {
            return app.map_or_else(Task::none, |id| self.dock_open_files(&id, drop));
        }
        let owner = claim.owner.clone();
        Task::perform(
            async move {
                let paths = drop.paths().to_vec();
                let folders = tokio::task::spawn_blocking(move || {
                    paths
                        .into_iter()
                        .take(dock::MAX_FOLDERS * 4)
                        .filter_map(|path| path.canonicalize().ok())
                        .filter(|path| path.is_dir())
                        .map(|path| enzimos_shell::desktop_portal::uri(&path))
                        .filter(|uri| dock::folder_path(uri).is_some())
                        .collect()
                })
                .await
                .unwrap_or_default();
                (drop, folders)
            },
            move |(drop, folders)| message(Event::Folders(owner, drop, folders, app)),
        )
    }

    fn dock_open_files(&mut self, id: &str, drop: FileDrop) -> Task<Message> {
        let Some(claim) = self.dock_owner() else {
            return Task::none();
        };
        let Some(app) = self
            .dock
            .entries
            .iter()
            .find(|entry| entry.group.id == id)
            .and_then(|entry| entry.group.file_target.clone())
        else {
            return Task::none();
        };
        let authority = Arc::clone(&claim.authority);
        self.dock.preview.clear();
        self.dock.action_serial = self.dock.action_serial.wrapping_add(1);
        let serial = self.dock.action_serial;
        let compositor = self.compositor.clone();
        Task::perform(
            async move {
                if !authority.is_active() {
                    return Err(tr("shell-plugin-authority-changed").into());
                }
                compositor.open_dock_files(app, drop.paths()).await?;
                drop.finish();
                Ok(())
            },
            move |result| message(Event::Done(serial, result)),
        )
    }

    fn dock_builtin(&mut self, builtin: Builtin) -> Task<Message> {
        let Some(authority) = self.dock_owner().map(|claim| Arc::clone(&claim.authority)) else {
            return Task::none();
        };
        self.dock.preview.clear();
        let uri = match builtin {
            Builtin::Action(Action::Overview) => {
                return self.spread_message(crate::window_spread::SpreadMessage::Toggle);
            }
            Builtin::Action(Action::Applications) => return Task::done(Message::ShowLauncher),
            Builtin::Folder(uri) => uri,
        };
        let compositor = self.compositor.clone();
        let root = self.root.clone();
        self.dock.action_serial = self.dock.action_serial.wrapping_add(1);
        let serial = self.dock.action_serial;
        Task::perform(
            async move {
                if !authority.is_active() {
                    return Err(tr("shell-plugin-authority-changed").into());
                }
                let path =
                    dock::folder_path(&uri).ok_or_else(|| tr("shell-dock-folder-unavailable"))?;
                compositor.open_dock_folder(&root, &path).await
            },
            move |result| message(Event::Done(serial, result)),
        )
    }

    fn dock_launch(&mut self, app: Option<AppTarget>, new: bool) -> Task<Message> {
        let Some(authority) = self
            .dock_owner()
            .filter(|_| self.dock_active())
            .map(|c| std::sync::Arc::clone(&c.authority))
        else {
            return Task::none();
        };
        let Some(app) = app else { return Task::none() };
        self.dock.action_serial = self.dock.action_serial.wrapping_add(1);
        let serial = self.dock.action_serial;
        let root = self.root.clone();
        let compositor = self.compositor.clone();
        Task::perform(
            async move {
                if !authority.is_active() {
                    return Err(tr("shell-plugin-authority-changed").into());
                }
                let app = enzimos_shell::search::catalogue::refresh_dock_target(app)?;
                if new {
                    compositor.launch_dock_app(&root, app).await
                } else {
                    compositor
                        .execute_search_target(&root, Target::App(app))
                        .await
                }
            },
            move |result| message(Event::Done(serial, result)),
        )
    }
    /// Runs an app's desktop-entry action; from the dock only while its plugin holds authority.
    pub(crate) fn dock_launch_action(
        &mut self,
        action: enzimos_shell::search::EntryAction,
        from_dock: bool,
    ) -> Task<Message> {
        let authority = self
            .dock_owner()
            .filter(|_| self.dock_active())
            .map(|c| std::sync::Arc::clone(&c.authority));
        if from_dock && authority.is_none() {
            return Task::none();
        }
        self.dock.action_serial = self.dock.action_serial.wrapping_add(1);
        let serial = self.dock.action_serial;
        let compositor = self.compositor.clone();
        Task::perform(
            async move {
                if from_dock && authority.is_some_and(|authority| !authority.is_active()) {
                    return Err(tr("shell-plugin-authority-changed").into());
                }
                let action = if from_dock {
                    enzimos_shell::search::catalogue::refresh_dock_action(action)?
                } else {
                    action
                };
                compositor.launch_desktop_action(action).await
            },
            move |result| message(Event::Done(serial, result)),
        )
    }
    pub(crate) fn dock_windows(
        &mut self,
        windows: Vec<WindowTarget>,
        action: &'static str,
    ) -> Task<Message> {
        let Some(authority) = self
            .dock_owner()
            .filter(|_| self.dock_active())
            .map(|c| std::sync::Arc::clone(&c.authority))
        else {
            return Task::none();
        };
        self.dock.action_serial = self.dock.action_serial.wrapping_add(1);
        let serial = self.dock.action_serial;
        let compositor = self.compositor.clone();
        Task::perform(
            async move {
                if action == "force-close" {
                    if !authority.is_active() {
                        return Err(tr("shell-plugin-authority-changed").into());
                    }
                    return compositor.dock_force_close(windows).await;
                }
                let mut result = Ok(());
                for window in windows {
                    if !authority.is_active() {
                        return Err(tr("shell-plugin-authority-changed").into());
                    }
                    if let Err(error) = compositor.dock_window_action(window, action).await {
                        result = Err(error);
                    }
                }
                result
            },
            move |result| message(Event::Done(serial, result)),
        )
    }
    fn dock_menu_action(&mut self, id: &str, action: &str) -> Task<Message> {
        let Some(entry) = self.dock.entries.iter().find(|e| e.group.id == id) else {
            return Task::none();
        };
        let group = entry.group.clone();
        if let Some(builtin) = group.builtin {
            return match (action, builtin) {
                ("open", item) => self.dock_builtin(item),
                ("pin", Builtin::Folder(uri)) => self.dock_save(Change::UnpinFolder(uri)),
                ("earlier" | "later", Builtin::Folder(uri)) => self.dock_save(Change::MoveFolder(
                    uri,
                    if action == "earlier" { -1 } else { 1 },
                )),
                ("settings", _) => self.dock_plugin_settings(),
                _ => Task::none(),
            };
        }
        match action {
            "pin" => self.dock_save(Change::Pin(group.id, !group.pinned)),
            "earlier" | "later" => self.dock_save(Change::Move(
                group.id,
                if action == "earlier" { -1 } else { 1 },
            )),
            "settings" => self.dock_plugin_settings(),
            "new" => self.dock_launch(group.app, !group.windows.is_empty()),
            action if action.starts_with("action:") => {
                let id = action.trim_start_matches("action:");
                group
                    .actions
                    .into_iter()
                    .find(|known| known.id == id)
                    .map_or_else(Task::none, |action| self.dock_launch_action(action, true))
            }
            "close" => self.dock_windows(
                group.windows.iter().map(|w| w.target.clone()).collect(),
                "close",
            ),
            "force-close" => self.dock_windows(
                group.windows.iter().map(|w| w.target.clone()).collect(),
                "force-close",
            ),
            "minimize" => self.dock_windows(
                group
                    .windows
                    .iter()
                    .filter(|w| !w.minimized && w.target.sidebar.is_none())
                    .map(|w| w.target.clone())
                    .collect(),
                "minimize",
            ),
            _ => {
                if let Some(w) = group
                    .windows
                    .iter()
                    .find(|w| action == format!("window:{}", w.target.stable_id))
                {
                    self.dock_windows(vec![w.target.clone()], "focus")
                } else {
                    Task::none()
                }
            }
        }
    }
    fn dock_plate_material(&self) -> Option<enzui_theme::MaterialStyle> {
        let prefs = &self.dock.preferences;
        if prefs.style == Style::Minimal || prefs.position == Position::Bar {
            return None;
        }
        let panels = self.metrics.islands.and_then(|_| self.chrome_glass());
        let material = if prefs.style.joins_frame(self.metrics) {
            dock::Material::Panels
        } else {
            prefs.material
        };
        material.glass(panels)
    }

    pub(crate) fn dock_material(&self) -> Option<enzui_theme::MaterialStyle> {
        if self.dock.preview.preview.is_some() || self.dock.menu.is_some() {
            self.dock_popup_material()
        } else {
            self.dock_plate_material()
        }
    }

    fn dock_popup_material(&self) -> Option<enzui_theme::MaterialStyle> {
        let prefs = &self.dock.preferences;
        if prefs.position == Position::Bar {
            self.metrics.islands.and_then(|_| self.chrome_glass())
        } else if prefs.style == Style::Minimal {
            self.metrics.islands.and_then(|_| self.panel_glass())
        } else {
            self.dock_plate_material()
        }
    }

    fn dock_popup_radius(&self) -> f32 {
        let prefs = &self.dock.preferences;
        if prefs.position == Position::Bar && self.metrics.islands.is_some() {
            return self.metrics.island_radius();
        }
        self.dock
            .geometry
            .as_ref()
            .filter(|_| prefs.position != Position::Bar && prefs.style != Style::Minimal)
            .map_or_else(
                || f32::from(self.metrics.radius),
                |geometry| geometry.radius,
            )
    }

    pub(crate) fn dock_icons(&self, origin: Origin, vertical: bool) -> Element<'_, Message> {
        let p = &self.dock.preferences;
        let theme = match origin {
            Origin::Bar => self.window_tokens(Some(self.panel)),
            Origin::Dock if p.style == Style::Minimal => self.tokens(),
            Origin::Dock => self.window_tokens(self.dock.window),
        };
        let translucent = theme.backdrop().is_some();
        let palette = theme.palette;
        let slots = dock::Slots::new(p, self.metrics, self.dock_beside_sidebar());
        let size = slots.icon;
        let target = slots.target;
        let edge = match (p.position, self.bar) {
            (Position::Bar, enzimos_shell::settings::BarEdge::Top) => Position::Top,
            (Position::Bar, enzimos_shell::settings::BarEdge::Bottom) => Position::Bottom,
            (position, _) => position,
        };
        let spacing = self.tokens().spacing;
        let frame_inset = if matches!(origin, Origin::Dock) && self.metrics.islands.is_none() {
            self.dock.geometry.as_ref().map_or(0.0, |geometry| {
                let (distance, inner_padding) = match edge {
                    Position::Left => (geometry.body.x, geometry.padding[1]),
                    Position::Right => (
                        geometry.screen.width - geometry.body.x - geometry.body.width,
                        geometry.padding[1],
                    ),
                    Position::Top => (geometry.body.y, geometry.padding[0]),
                    _ => (
                        geometry.screen.height - geometry.body.y - geometry.body.height,
                        geometry.padding[0],
                    ),
                };
                (f32::from(self.metrics.frame) - distance - inner_padding).max(0.0)
            })
        } else {
            0.0
        };
        let cross = (target - frame_inset).max(1.0);
        let slot_padding = edge_padding(edge, target - cross);
        let concentric = self
            .dock
            .geometry
            .as_ref()
            .filter(|_| matches!(origin, Origin::Dock) && p.style != Style::Minimal)
            .map(|geometry| {
                let gap = geometry.padding[usize::from(geometry.vertical)];
                (geometry.radius - gap).clamp(0.0, cross / 2.0)
            });
        let radius = if matches!(origin, Origin::Bar) {
            self.metrics.bar_item_radius(7.0).min(cross / 2.0)
        } else if p.follow_dock_highlight {
            dock::scaled_radius(p.highlight_radius, cross).max(concentric.unwrap_or(0.0))
        } else {
            dock::scaled_radius(p.highlight_radius, cross)
        };
        // Match the end-cap inset on outer corners. Frame joins stay square.
        let framed = self.dock.geometry.as_ref().is_some_and(|g| g.framed);
        let end_corners = |first: bool, last: bool| -> Option<iced::border::Radius> {
            let outer = concentric.filter(|outer| *outer > radius + 0.5)?;
            if !first && !last {
                return None;
            }
            let mut corners = iced::border::Radius::new(radius);
            let set = |corner: &mut f32, end: bool, open: bool| {
                if end && (open || !framed) {
                    *corner = outer;
                }
            };
            let (top, bottom, left, right) = (
                edge != Position::Top,
                edge != Position::Bottom,
                edge != Position::Left,
                edge != Position::Right,
            );
            if vertical {
                set(&mut corners.top_left, first, left);
                set(&mut corners.top_right, first, right);
                set(&mut corners.bottom_left, last, left);
                set(&mut corners.bottom_right, last, right);
            } else {
                set(&mut corners.top_left, first, top);
                set(&mut corners.bottom_left, first, bottom);
                set(&mut corners.top_right, last, top);
                set(&mut corners.bottom_right, last, bottom);
            }
            Some(corners)
        };
        use enzui_widgets::pressable::{
            PressableStyle, PressableTokens, SurfaceColors, enz_pressable,
        };
        let plane = if translucent {
            palette.background
        } else {
            palette.surface
        };
        let contrast = self
            .desired_settings
            .theme_scheme
            .as_deref()
            .and_then(enzimos_shell::theme_palette::Scheme::from_id_str)
            .is_some_and(|scheme| scheme.style == enzimos_shell::theme_palette::Style::Contrast);
        let visible_ink = |ink| enzui_theme::Palette::with_contrast_on(plane, ink, 3.0);
        let muted_ink = visible_ink(palette.text_muted);
        let mut pressable = PressableTokens::from_palette(&palette);
        pressable.focus_ring = visible_ink(palette.focus_ring);
        if contrast {
            pressable.focus_ring_width = pressable.focus_ring_width.max(3.0);
        }
        let selected = if translucent {
            palette.text.scale_alpha(0.16)
        } else {
            palette.surface_selected
        };
        let active_plane = enzui_widgets::surface_interaction::composite(
            iced::Color { a: 1.0, ..plane },
            selected,
        );
        let actionable_accent =
            enzui_theme::Palette::with_contrast_on(active_plane, palette.accent, 3.4);
        let badge_size = enzui_widgets::badge::BadgeSizeTokens {
            height: spacing.lg(),
            text_size: enzui_theme::TypographyScale::ambient().label_size,
            radius: spacing.sm(),
            padding_x: spacing.space1,
            min_width: spacing.lg(),
            icon_size: 0.0,
            icon_gap: 0.0,
        };
        let badge_height = badge_size
            .height
            .max(enzui_widgets::badge::BadgeSize::Sm.line_height_px());
        let icons_only = matches!(origin, Origin::Dock) && p.style == Style::Minimal;
        let in_bar = matches!(origin, Origin::Bar);
        let icon_column = target - 2.0 * spacing.space1;
        let count_width = |group: &Group| {
            (in_bar && p.indicator == Indicator::Count && group.windows.len() > 1).then(|| {
                let label = count_label(group.windows.len());
                (badge_size.text_size * 0.85 * label.len() as f32 + 2.0 * badge_size.padding_x)
                    .max(badge_size.min_width)
            })
        };
        let button_width = |group: &Group| {
            count_width(group).map_or(target, |pill| icon_column + pill + spacing.space1)
        };
        use iced::widget::tooltip::Position as Tooltip;
        let tooltip = match p.position {
            Position::Left => Tooltip::Right,
            Position::Right => Tooltip::Left,
            Position::Top => Tooltip::Bottom,
            Position::Bar if self.bar == enzimos_shell::settings::BarEdge::Top => Tooltip::Bottom,
            _ => Tooltip::Top,
        };
        let tip = enzui_widgets::tooltip::TooltipTokens {
            radius: self.dock_popup_radius(),
            gap: spacing.sm(),
            padding_x: spacing.space5,
            ..enzui_widgets::tooltip::TooltipTokens::from_palette(&self.tokens().palette)
        };
        let pinned = self.dock.pinned;
        let desktop_ids = self
            .dock
            .entries
            .iter()
            .filter_map(|entry| enzimos_shell::launcher_badges::group_id(&entry.group))
            .fold(
                std::collections::HashMap::<_, usize>::new(),
                |mut counts, id| {
                    *counts.entry(id).or_default() += 1;
                    counts
                },
            );
        let mut buttons = Vec::new();
        let mut favorites: Vec<_> = self.dock.entries[..pinned].iter().collect();
        if let Some(order) = &self.dock.pending_pin_order {
            favorites.sort_by_key(|entry| {
                order
                    .iter()
                    .position(|id| id == &entry.group.id)
                    .unwrap_or(order.len())
            });
        }
        let rows = favorites
            .into_iter()
            .map(|entry| (&entry.group, Some(&entry.model)))
            .chain(self.dock.strip.trailing.iter().map(|slot| {
                let model = self.dock.entries[pinned..]
                    .iter()
                    .find(|entry| entry.group.id == slot.group.id)
                    .map(|entry| &entry.model);
                (&slot.group, model)
            }))
            .collect::<Vec<_>>();
        let last_row = rows.len().saturating_sub(1);
        for (row, (group, model)) in rows.into_iter().enumerate() {
            let id = group.id.clone();
            let width = button_width(group);
            let Some(model) = model else {
                let icon = container(group_icon(group, size, &palette, icons_only))
                    .center_x(width)
                    .center_y(target);
                buttons.push((id, icon.into()));
                continue;
            };
            let slot = if vertical {
                iced::Size::new(cross, target)
            } else {
                iced::Size::new(width, cross)
            };
            let active = group.windows.iter().any(|w| w.active);
            let active_background = p.active_background;
            let running = !group.windows.is_empty();
            let desktop_id = enzimos_shell::launcher_badges::group_id(group);
            let badge = desktop_id
                .as_ref()
                .and_then(|id| self.dock.badges.get(id))
                .copied()
                .unwrap_or_default();
            let urgent = badge.urgent || group.windows.iter().any(|window| window.urgent);
            let count = group.windows.len();
            let numbered = p.indicator == Indicator::Count && count > 1;
            let compact_count = count_width(group);
            let count_inset = if numbered && compact_count.is_none() {
                badge_height + spacing.space1
            } else {
                0.0
            };
            let glyph_pad = if edge == Position::Top {
                iced::Padding::ZERO.top(count_inset)
            } else {
                iced::Padding::ZERO.bottom(count_inset)
            };
            let backing = if icons_only { 6.0 } else { 0.0 };
            let icon = container(group_icon(
                group,
                size.min(
                    (slot.width.min(slot.height - count_inset) - spacing.space1 * 2.0 - backing)
                        .max(spacing.space1),
                ),
                &palette,
                icons_only,
            ))
            .center_x(if compact_count.is_some() {
                icon_column
            } else {
                slot.width
            })
            .center_y(slot.height)
            .padding(glyph_pad);
            let mut layers: Vec<Element<'_, Message>> = vec![
                container(icon)
                    .align_left(slot.width)
                    .center_y(slot.height)
                    .into(),
            ];
            if urgent {
                let inset = pressable.focus_ring_width + 1.0;
                let contour = visible_ink(palette.warning);
                layers.push(
                    container(
                        container(space())
                            .width((slot.width - 2.0 * inset).max(0.0))
                            .height((slot.height - 2.0 * inset).max(0.0))
                            .style(move |_| container::Style {
                                border: iced::Border {
                                    width: 2.0,
                                    color: contour,
                                    radius: (radius - inset).max(0.0).into(),
                                },
                                ..Default::default()
                            }),
                    )
                    .center_x(slot.width)
                    .center_y(slot.height)
                    .into(),
                );
            } else {
                layers.push(space().into());
            }
            if group.builtin.is_none() && p.indicator != Indicator::None {
                let color = if active { actionable_accent } else { muted_ink };
                let marker = if numbered {
                    let pill = window_count_badge(
                        &count_label(count),
                        badge_size,
                        &palette,
                        if active {
                            actionable_accent
                        } else {
                            palette.text
                        },
                    );
                    if let Some(pill_width) = compact_count {
                        container(container(pill).center_x(pill_width).center_y(slot.height))
                            .padding(iced::Padding::ZERO.right(spacing.space1))
                            .align_right(slot.width)
                            .into()
                    } else {
                        count_corner(pill, edge, slot, spacing)
                    }
                } else {
                    window_indicator(p.indicator, count, color, edge, slot, spacing)
                };
                layers.push(
                    enzui_widgets::motion::motion(
                        marker,
                        running,
                        enzui_widgets::motion::MotionEffect::Fade,
                    )
                    .enter_on_mount()
                    .into(),
                );
            }
            if let Some(label) = badge.label() {
                use enzui_widgets::badge::{BadgeSizeTokens, BadgeTone, enz_badge};
                let compact = size < 20.0;
                let badge_height = if compact { 11.0 } else { 14.0 };
                let needs_compact_badge = numbered
                    && compact_count.is_none()
                    && slot.height < count_inset + badge_height + size.min(16.0) + spacing.space1;
                let indicator = if needs_compact_badge {
                    let diameter = spacing.space3;
                    container(space())
                        .width(diameter)
                        .height(diameter)
                        .style(move |_| container::Style {
                            background: Some(actionable_accent.into()),
                            border: iced::Border::default().rounded(diameter / 2.0),
                            ..Default::default()
                        })
                        .into()
                } else {
                    enz_badge(&label)
                        .tone(BadgeTone::AccentStrong)
                        .size_tokens(BadgeSizeTokens {
                            height: badge_height,
                            text_size: if compact { 8.0 } else { 9.0 },
                            radius: 7.0,
                            padding_x: 2.0,
                            min_width: 11.0,
                            icon_size: 0.0,
                            icon_gap: 0.0,
                        })
                        .into_element()
                };
                let notification = container(indicator)
                    .padding(if needs_compact_badge {
                        pressable.focus_ring_width + 4.0
                    } else {
                        spacing.space1
                    })
                    .align_top(slot.height);
                let notification: Element<'_, Message> = if compact_count.is_some() {
                    container(notification.align_right(icon_column))
                        .align_left(slot.width)
                        .into()
                } else if edge == Position::Top && numbered {
                    notification.align_left(slot.width).into()
                } else {
                    notification.align_right(slot.width).into()
                };
                layers.push(notification);
            }
            let progress = desktop_id
                .as_ref()
                .filter(|id| desktop_ids.get(*id) == Some(&1))
                .and_then(|id| self.dock_progress(id, badge.progress));
            if let Some(percent) = progress {
                layers.push(progress_mark(
                    percent,
                    edge,
                    slot,
                    palette.meter_track(),
                    actionable_accent,
                ));
            }
            let mut label = if group.builtin.is_some() {
                group.title.clone()
            } else {
                tr!("shell-dock-window-count", "title" => group.title.clone(), "count" => count)
            };
            if group.pinned {
                label.push_str(tr("shell-kept-in-dock"));
            }
            if badge.count_visible && badge.count > 0 {
                label.push_str(&tr!("shell-dock-unread-count", "count" => badge.count));
            }
            if urgent {
                label.push_str(tr("shell-needs-attention"));
            }
            if let Some(percent) = progress {
                label.push_str(&tr!("shell-dock-progress", "percent" => percent));
            }
            let mut semantics = Semantics::new(Role::Button).label(label);
            if running {
                semantics = semantics.selected(active);
            }
            let sole = self
                .dock
                .snapshot
                .as_ref()
                .and_then(|snapshot| dock::sole_window(group, &snapshot.windows));
            if count > 1 && sole.is_none() {
                let expanded = self.dock.menu.as_ref().is_some_and(|menu| menu.id == id);
                semantics = semantics
                    .expanded_state_only(expanded)
                    .description(tr(if expanded {
                        "shell-dock-window-menu-open"
                    } else {
                        "shell-dock-opens-window-menu"
                    }));
            }
            let button = enz_pressable(
                enzui_widgets::decorative::decorative(
                    iced::widget::stack(layers)
                        .width(slot.width)
                        .height(slot.height),
                )
                .into(),
                message(Event::Click(id.clone())),
            )
            .style(PressableStyle::Plain)
            .tokens(pressable)
            .width(slot.width)
            .padding(0)
            .radius(radius)
            .surface_colors_resolved({
                move |_| SurfaceColors {
                    background: (active && active_background).then_some(selected),
                    hover_background: Some(if active && active_background {
                        selected
                    } else {
                        iced::Color::TRANSPARENT
                    }),
                    border: None,
                }
            })
            .semantics(semantics)
            .id(format!("dock-app-{id}").into())
            .enabled(group.builtin.is_some() || group.app.is_some() || running)
            .into_element();
            let button = match end_corners(row == 0, row == last_row) {
                Some(corners) => enzui_widgets::rounded_clip::rounded_clip(button, corners).into(),
                None => button,
            };
            let hover_id = id.clone();
            let leave_id = id.clone();
            let button = mouse_area(container(button).padding(slot_padding))
                .on_enter(message(Event::Preview(crate::dock_hover::Event::Enter(
                    hover_id, origin,
                ))))
                .on_exit(message(Event::Preview(crate::dock_hover::Event::Leave(
                    leave_id,
                ))));
            let button = if group.app.is_some() {
                button.on_middle_press(message(Event::Launch(id.clone())))
            } else {
                button
            };
            let button: Element<'_, Message> = if group.windows.len() > 1 {
                let scroll = if in_bar {
                    &self.dock.bar_scroll
                } else {
                    &self.dock.dock_scroll
                };
                iced::widget::stack([
                    button.into(),
                    Element::new(crate::dock_hover::WheelTarget {
                        id: id.clone(),
                        size: iced::Size::new(width, target),
                        scroll: scroll.clone(),
                    }),
                ])
                .into()
            } else {
                button.into()
            };
            let button: Element<'_, Message> = if running && p.hover_previews {
                button
            } else {
                enzui_widgets::tooltip::FadeTooltip::new(button, group.title.clone(), tooltip)
                    .tokens(tip)
                    .delay(crate::dock_hover::DWELL)
                    .into()
            };
            let menu_id = id.clone();
            let button = enz_context_menu_host(button, model, &self.dock.closed, move |event| {
                message(Event::Invoke(menu_id.clone(), origin, event))
            })
            .into();
            let button = if group.file_target.is_some() {
                let hover = group.id.clone();
                enz_file_drop_target_with_receipt(button, move |drop| {
                    message(Event::DropOnApp(id.clone(), drop))
                })
                .copy_only(true)
                .on_hover(move |hovered| message(Event::DragHover(hover.clone(), hovered)))
                .key(&group.id)
                .into()
            } else {
                button
            };
            buttons.push((group.id.clone(), button));
        }
        let mut items = Vec::new();
        let trailing = buttons.split_off(pinned);
        if pinned > 0 {
            let mut list = enzui_widgets::reorder_list::enz_reorder_list(buttons, |request| {
                message(Event::Reorder(request))
            })
            .spacing(slots.spacing)
            .row_radius(radius)
            .row_inset(spacing.space1)
            .drag_through_children(true)
            .animate_changes();
            let span = slots.span(pinned);
            list = if vertical {
                list.width(Length::Fixed(target))
                    .height(Length::Fixed(span))
            } else {
                list.horizontal()
                    .width(if in_bar && p.indicator == Indicator::Count {
                        Length::Shrink
                    } else {
                        Length::Fixed(span)
                    })
                    .height(Length::Fixed(target))
            };
            items.push(("dock:pinned-strip".into(), list.into_element()));
        }
        let divider = self.dock.strip.divider.value() * slots.separator_span();
        if divider > 0.0 {
            let thickness = divider.min(enzui_theme::text_defaults::focus_ring_width() / 2.0);
            let mark = container(space())
                .width(if vertical { spacing.lg() } else { thickness })
                .height(if vertical { thickness } else { spacing.lg() })
                .style(move |_| container::Style {
                    background: Some(palette.border_strong.into()),
                    ..Default::default()
                });
            let rule = if vertical {
                container(mark).center_x(target).center_y(divider)
            } else {
                container(mark).center_x(divider).center_y(target)
            };
            items.push(("dock:divider".into(), rule.into()));
        }
        for (index, ((id, button), slot)) in trailing
            .into_iter()
            .zip(&self.dock.strip.trailing)
            .enumerate()
        {
            use enzui_widgets::motion::{MotionEffect, motion};
            let gap = if index == 0 && pinned == 0 {
                0.0
            } else {
                slots.spacing
            };
            let extent = slot.extent() * (button_width(&slot.group) + gap);
            let button =
                container(motion(button, !slot.departing, MotionEffect::Fade).enter_on_mount())
                    .clip(true);
            let button = if vertical {
                button.center_x(target).align_bottom(extent)
            } else {
                button.align_right(extent).center_y(target)
            };
            items.push((id, button.into()));
        }
        let icons: Element<'_, Message> = if vertical {
            enzui_widgets::keyed_row::keyed_column(items).into()
        } else {
            enzui_widgets::keyed_row::keyed_row(items).into()
        };
        if matches!(origin, Origin::Bar) {
            self.dock_folder_target(icons)
        } else {
            icons
        }
    }
    pub(crate) fn dock_view(&self) -> Element<'_, Message> {
        let Some(rest) = self.dock.geometry.as_ref() else {
            return space().into();
        };
        let p = &self.dock.preferences;
        let empty = self.dock.entries.is_empty();
        let shares_sidebar = self.dock_beside_sidebar();
        let live = self.dock.strip.active().then(|| {
            let slots = dock::Slots::new(p, self.metrics, shares_sidebar);
            dock::geometry(
                p,
                self.dock.strip.span(slots, self.dock.pinned),
                rest.screen,
                self.bar,
                self.metrics,
                self.desktop_edges(),
                shares_sidebar,
            )
        });
        let g = live.as_ref().unwrap_or(rest);
        let progress = self.dock.reveal.value();
        let slide = 1.0 - progress;
        let offset = match p.position {
            Position::Left => iced::Vector::new(-(g.body.x + g.body.width) * slide, 0.0),
            Position::Right => iced::Vector::new((g.screen.width - g.body.x) * slide, 0.0),
            Position::Top => iced::Vector::new(0.0, -(g.body.y + g.body.height) * slide),
            _ => iced::Vector::new(0.0, (g.screen.height - g.body.y) * slide),
        };
        let palette = self.window_tokens(self.dock.window).palette;
        let input = self.dock.window.and_then(|id| self.surface_inputs.get(&id));
        let glass_supported = input.is_some_and(SurfaceInput::glass_supported);
        let glass = self.dock_plate_material().filter(|_| {
            glass_supported
                && (!g.framed || input.is_some_and(SurfaceInput::glass_supports_corners))
        });
        let popup_radius = self.dock_popup_radius();
        let window_rounding = f32::from(self.desired_settings.compositor.rounding());
        let preview = self.dock.preview.preview.as_ref().map(|p| {
            let radius = crate::dock_hover::preview_radius(
                &p.windows,
                p.bounds,
                popup_radius,
                window_rounding,
            );
            (p.bounds, radius)
        });
        let preview_glass = preview
            .and_then(|_| self.dock_popup_material())
            .filter(|_| glass_supported);
        let visible = g.body + offset;
        let radius = iced::border::Radius::new(g.radius);
        let radius = if g.framed {
            match p.position {
                Position::Left => radius.left(0.0),
                Position::Right => radius.right(0.0),
                Position::Top => radius.top(0.0),
                _ => radius.bottom(0.0),
            }
        } else {
            radius
        };
        let on_bottom = g.framed && shares_sidebar;
        let radius = if on_bottom { radius.bottom(0.0) } else { radius };
        let mask = if self.dock.menu.is_some() {
            enzimos_shell::desktop_glass::InputMask::Full
        } else {
            let mut regions: Vec<_> = preview
                .into_iter()
                .map(|(bounds, radius)| (bounds, radius.into()))
                .collect();
            if p.position != Position::Bar && !empty && !self.dock.hidden && progress > 0.0 {
                let input_radius = if p.style == Style::Minimal {
                    0.0.into()
                } else {
                    radius
                };
                regions.push((visible, input_radius));
            }
            enzimos_shell::desktop_glass::InputMask::Rounded {
                regions,
                canvas: g.screen,
            }
        };
        let mut layers: Vec<Element<'_, Message>> =
            vec![space().width(Length::Fill).height(Length::Fill).into()];
        if p.position != Position::Bar {
            let (mut join, mut body_layer) = (None, None);
            if progress > 0.0 {
                if g.framed {
                    use enzimos_shell::reveal::{FrameJoin, JoinEdge};
                    let inset = f32::from(self.metrics.frame);
                    let outside_frame = iced::Rectangle::new(
                        iced::Point::new(inset, inset),
                        iced::Size::new(
                            g.screen.width - 2.0 * inset,
                            g.screen.height - 2.0 * inset,
                        ),
                    );
                    if let Some(bounds) = visible.intersection(&outside_frame) {
                        join = Some(Element::new(JoinedDock(FrameJoin {
                            edge: match p.position {
                                Position::Left => JoinEdge::Left,
                                Position::Right => JoinEdge::Right,
                                Position::Top => JoinEdge::Top,
                                _ => JoinEdge::Bottom,
                            },
                            on_bottom: on_bottom.then(|| self.metrics.radius.into()),
                            bounds,
                            radius: g.radius,
                            color: self
                                .chrome_color()
                                .unwrap_or_else(|| self.tokens().palette.surface),
                            shadow_level: if glass.is_none() {
                                self.desired_settings.bar_shadow
                            } else {
                                0
                            },
                            solid: glass.is_none(),
                        })));
                    }
                }
                let icons = self.dock_icons(Origin::Dock, g.vertical);
                let width = (g.body.width - 2.0 * g.padding[1]).max(1.0);
                let height = (g.body.height - 2.0 * g.padding[0]).max(1.0);
                let mut scroll = enzui_widgets::scroll_view::enz_scroll_view(icons)
                    .width(Length::Shrink.max(width))
                    .height(Length::Shrink.max(height));
                if !g.vertical {
                    scroll = scroll.axis(enzui_widgets::scroll_view::Axis::Horizontal);
                }
                let shadow = if !g.framed
                    && p.style != Style::Minimal
                    && p.style != Style::Panel
                    && glass.is_none()
                    && self.desired_settings.bar_shadow > 0
                {
                    let (opacity, reach) = enzimos_shell::desktop_frame::island_shadow_look(
                        self.desired_settings.bar_shadow,
                        self.chrome_light(),
                    );
                    iced::Shadow {
                        color: iced::Color {
                            a: opacity,
                            ..palette.shadow
                        },
                        blur_radius: reach,
                        offset: iced::Vector::ZERO,
                    }
                } else {
                    iced::Shadow::default()
                };
                let dark_glass = glass.is_some() && palette.is_dark();
                let fill = if dark_glass && glass == Some(enzui_theme::MaterialStyle::FlatFrosted) {
                    use iced::{Color, gradient::Linear};
                    Some(
                        Linear::new(std::f32::consts::PI)
                            .add_stop(0.0, Color::WHITE.scale_alpha(0.085))
                            .add_stop(0.55, Color::WHITE.scale_alpha(0.018))
                            .add_stop(1.0, Color::TRANSPARENT)
                            .into(),
                    )
                } else {
                    (p.style != Style::Minimal && glass.is_none() && !g.framed)
                        .then_some(palette.surface.into())
                };
                let body = self.dock_folder_target(
                    container(crate::plugin_applications::dock_scroll::dock_scroll(
                        scroll.into_element(),
                        self.dock.dock_scroll.clone(),
                        !g.vertical,
                    ))
                    .padding(g.padding)
                    .center_x(g.body.width)
                    .center_y(g.body.height)
                    .style(move |_| container::Style {
                        background: fill,
                        border: iced::Border::default().rounded(radius),
                        shadow,
                        ..Default::default()
                    })
                    .into(),
                );
                let body = mouse_area(body)
                    .on_enter(message(Event::Hover(true)))
                    .on_exit(message(Event::Hover(false)));
                body_layer = Some(
                    container(iced::widget::float(body).translate(move |_, _| offset))
                        .padding(iced::Padding::ZERO.top(g.body.y).left(g.body.x))
                        .into(),
                );
            }
            layers.extend(
                [join, body_layer]
                    .into_iter()
                    .map(|layer| layer.unwrap_or_else(|| space().into())),
            );
        }
        if let Some((_, radius)) = preview
            && let Some(preview) = self.dock_preview_view(radius, preview_glass.is_some())
        {
            layers.push(preview);
        }
        let canvas = iced::widget::stack(layers)
            .width(Length::Fill)
            .height(Length::Fill);
        let menu = self.dock.menu.as_ref();
        let view = enz_optional_point_context_menu_host(
            canvas,
            menu.map(|m| (&m.model, &m.state)),
            |event| message(Event::Menu(event)),
        );
        let view = if let Some(menu) = menu {
            view.label(tr!("shell-dock-menu-for-app", "title" => menu.title.clone()))
        } else {
            view
        };
        let menu_glass = menu
            .and_then(|_| self.dock_popup_material())
            .filter(|_| glass_supported);
        let overlay_defaults = menu.map(|_| {
            let mut theme = self.window_tokens(self.dock.window);
            theme.shape.popup = enzui_theme::RadiusStep::Window;
            theme.window_radius = popup_radius;
            theme.palette.surface_elevated = theme.palette.surface;
            theme
        });
        let Some(id) = self.dock.window else {
            return view.into();
        };
        let mut regions = Vec::new();
        if glass.is_some() && progress > 0.0 {
            regions.push((visible, radius));
        }
        if let Some((bounds, radius)) = preview.filter(|_| preview_glass.is_some()) {
            regions.push((bounds, radius.into()));
        }
        enzimos_shell::desktop_glass::fixed_glass_with_input(
            view.into(),
            enzimos_shell::desktop_glass::WindowGlass {
                input: input.cloned(),
                style: glass.or(preview_glass).or(menu_glass),
                tint: self.glass_tint(id, self.tokens().palette.surface),
                light_ink: self.window_ink(id),
                reduced_motion: self.tokens().motion.reduced_motion,
                shadow: (!g.framed && p.style != Style::Panel)
                    .then(|| {
                        enzimos_shell::desktop_frame::bar_glass_shadow(
                            self.desired_settings.bar_shadow,
                            self.light,
                            p.position == Position::Bottom,
                        )
                    })
                    .flatten(),
                pending: false,
            },
            regions,
            mask,
            overlay_defaults,
        )
    }
    pub(crate) fn dock_search_host<'a>(
        &'a self,
        item: &enzimos_shell::search::Item,
        id: iced::advanced::widget::Id,
        action: Element<'a, Message>,
    ) -> Element<'a, Message> {
        if !has_menu(item) {
            return action;
        }
        let state = if self
            .dock
            .search_item
            .as_ref()
            .is_some_and(|(_, known)| *known == id)
        {
            &self.dock.search_state
        } else {
            &self.dock.closed
        };
        let item_for_hold = item.clone();
        let id_for_hold = id.clone();
        let action: Element<'a, Message> = enzimos_shell::secondary_press::secondary_press(
            action,
            Some(move |point: iced::Point| {
                message(Event::Search(
                    Box::new(item_for_hold.clone()),
                    id_for_hold.clone(),
                    ContextMenuEvent::Invoked(
                        enzui_core::context_menu::InvocationKind::Pointer(
                            enzui_core::context_menu::Point::new(point.x, point.y),
                        ),
                    ),
                ))
            }),
        )
        .reduced_motion(self.tokens().motion.reduced_motion)
        .into();
        let item = item.clone();
        enz_context_menu_host(action, &self.dock.search_model, state, move |event| {
            message(Event::Search(Box::new(item.clone()), id.clone(), event))
        })
        .into()
    }

    pub(crate) fn dock_search_open_menu_for(
        &mut self,
        item: enzimos_shell::search::Item,
        id: iced::advanced::widget::Id,
    ) -> Task<Message> {
        let Some(window) = self.search.window else { return Task::none() };
        enzimos_shell::widget_bounds::bounds(window, id.clone()).then(move |bounds| {
            let Some(rect) = bounds else { return Task::none() };
            Task::done(message(Event::Search(
                Box::new(item.clone()), id.clone(),
                ContextMenuEvent::Invoked(enzui_core::context_menu::InvocationKind::Keyboard(
                    enzui_core::context_menu::Rect::new(rect.x, rect.y, rect.width, rect.height),
                )),
            )))
        })
    }
    fn dock_can_offer_opt_in(&self) -> bool {
        !self.dock.search_saving
            && self.dock.search_offer.is_some()
            && self.dock_owner().is_none_or(|claim| {
                claim.owner.id == enzimos_shell::plugins::applications::DOCK_PLUGIN
            })
    }

    pub(crate) fn toggle_dock(&mut self) -> Task<Message> {
        if let Some(owner) = self.dock_owner() {
            return self.dock_save(Change::Enabled(!owner.preferences.enabled));
        }
        // The bundled Dock starts disabled, so it has no live owner to save through.
        self.dock_enable(None)
    }

    fn dock_enable(&mut self, item: Option<enzimos_shell::search::Item>) -> Task<Message> {
        if !self.dock_can_offer_opt_in() {
            return Task::none();
        }
        let Some((offer, settings)) = self
            .dock
            .search_offer
            .clone()
            .zip(self.settings_store.clone())
        else {
            return Task::none();
        };
        let pin = item.map(|item| {
            item.dock_pin_id(|id| {
                offer.config()["pins"]
                    .as_array()
                    .is_some_and(|pins| pins.iter().any(|pin| pin == id))
            })
            .to_owned()
        });
        self.dock.search_saving = true;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let store = enzimos_shell::plugins::store::Store::for_settings(settings)?;
                    match pin {
                        Some(id) => store.enable_dock_and_pin(&offer, id),
                        None => store.enable_dock(offer.digest(), true),
                    }
                    .map(|_| ())
                })
                .await
                .map_err(|_| tr("shell-application-surface-writer-stopped").to_owned())?
            },
            |result| message(Event::SearchSaved(result)),
        )
    }

    fn dock_search_menu(
        &mut self,
        item: enzimos_shell::search::Item,
        id: iced::advanced::widget::Id,
        event: ContextMenuEvent,
    ) -> Task<Message> {
        if let ContextMenuEvent::Invoked(invocation) = event {
            if !has_menu(&item) {
                return Task::none();
            }
            let app = item.is_installed_app();
            let active = self.dock_active();
            let dock = app && (active || self.dock_can_offer_opt_in());
            let pin_id =
                item.dock_pin_id(|id| self.dock.preferences.pins.iter().any(|pin| pin == id));
            let pinned = active && self.dock.preferences.pins.iter().any(|id| id == pin_id);
            let can_pin = if active {
                pinned || self.dock.preferences.pins.len() < 32
            } else {
                self.dock
                    .search_offer
                    .as_ref()
                    .and_then(|record| record.config()["pins"].as_array())
                    .is_some_and(|pins| {
                        let contains = |id: &str| pins.iter().any(|pin| pin == id);
                        pins.len() < 32 || contains(item.dock_pin_id(contains))
                    })
            };
            let mut rows = vec![MenuEntryModel::command("open", tr("shell-open"))];
            rows.extend(item.actions.iter().map(action_row));
            rows.push(MenuEntryModel::separator("search"));
            if app {
                let first = self.search.preferences.favorites.contains(&item.id);
                rows.push(
                    MenuEntryModel::command(
                        if first { "unpin-app" } else { "pin-app" },
                        if first {
                            tr("shell-unpin-from-apps")
                        } else {
                            tr("shell-pin-to-apps")
                        },
                    )
                    .icon(if first { "pin-off" } else { "pin" }),
                );
            } else if let Some(folder) = folder(&item) {
                rows.push(if self.search.has_place(folder) {
                    MenuEntryModel::command("hide-place", tr("shell-remove-from-places"))
                        .icon("pin-off")
                } else {
                    MenuEntryModel::command("add-place", tr("shell-pin-to-places")).icon("pin")
                });
            } else if matches!(item.target, Some(Target::File { .. })) {
                rows.push(
                    MenuEntryModel::command("show-in-files", tr("shell-show-in-files"))
                        .icon("folder"),
                );
                if item.id.starts_with("recent:") {
                    rows.push(
                        MenuEntryModel::command("clear-recent", tr("shell-clear-recent-files"))
                            .icon("trash-2"),
                    );
                }
            }
            if takes_quick_key(&item) {
                rows.push(
                    MenuEntryModel::command("quick-key", tr("shell-assign-quick-key"))
                        .icon("keyboard"),
                );
            }
            if dock {
                rows.push(
                    MenuEntryModel::command(
                        if active { "pin" } else { "enable-and-pin" },
                        if pinned {
                            tr("shell-remove-from-dock")
                        } else if active {
                            tr("shell-keep-in-dock")
                        } else {
                            tr("shell-enable-dock-and-pin")
                        },
                    )
                    .icon(if pinned { "pin-off" } else { "pin" })
                    .enabled(can_pin),
                );
                rows.push(MenuEntryModel::command(
                    "settings",
                    tr("shell-dock-settings"),
                ));
            }
            if item.app_kind.is_removable() {
                rows.push(MenuEntryModel::separator("before-remove"));
                rows.push(MenuEntryModel::command("remove", "Remove…").icon("trash-2"));
            }
            self.dock.search_model = MenuModel::new(rows);
            self.dock.search_state.open_with_restore(
                invocation,
                FocusRestoreTarget::Widget("quick-search-input".into()),
            );
            self.dock.search_item = Some((item, id));
            return Task::none();
        }
        if self
            .dock
            .search_item
            .as_ref()
            .is_none_or(|(_, current)| *current != id)
        {
            return Task::none();
        }
        let update = apply_event_restoring::<Message>(
            &mut self.dock.search_model,
            &mut self.dock.search_state,
            &event,
        );
        let activated = update.activated().cloned();
        let action = match activated
            .as_ref()
            .map(enzui_core::menu_model::EntryId::as_str)
        {
            Some("pin") if self.dock_active() => {
                let id =
                    item.dock_pin_id(|id| self.dock.preferences.pins.iter().any(|pin| pin == id));
                let pinned = self.dock.preferences.pins.iter().any(|pin| pin == id);
                self.dock_save(Change::Pin(id.to_owned(), !pinned))
            }
            Some("enable-and-pin") => self.dock_enable(Some(item)),
            Some("open") => {
                let ticket = self.search.model.ticket(&item);
                self.search_message(crate::quick_search::Message::Activate(ticket))
            }
            Some(action @ ("pin-app" | "unpin-app")) => {
                self.search_message(crate::quick_search::Message::Launcher(
                    crate::quick_search::LauncherEvent::Pin(item.id, action == "pin-app"),
                ))
            }
            Some(action @ ("add-place" | "hide-place")) => folder(&item)
                .map(std::path::Path::to_path_buf)
                .map_or_else(Task::none, |path| {
                    self.search_message(crate::quick_search::Message::Launcher(
                        crate::quick_search::LauncherEvent::Place(path, action == "add-place"),
                    ))
                }),
            Some("quick-key") => {
                let ticket = self.search.model.ticket(&item);
                self.search_message(crate::quick_search::Message::Alias(ticket))
            }
            Some("show-in-files") => {
                self.search_message(crate::quick_search::Message::ShowInFiles(item.id))
            }
            Some("clear-recent") => self.search_message(crate::quick_search::Message::Launcher(
                crate::quick_search::LauncherEvent::ClearRecent,
            )),
            Some(id) if id.starts_with("action:") => {
                let id = id.trim_start_matches("action:");
                item.actions
                    .into_iter()
                    .find(|known| known.id == id)
                    .map_or_else(Task::none, |action| {
                        let task = self.dock_launch_action(action, false);
                        Task::batch([task, self.close_search()])
                    })
            }
            Some("remove") if item.app_kind.is_removable() => {
                let close = self.close_search();
                let open = self.open_remove_app_dialog(item);
                Task::batch([close, open])
            }
            Some("settings") if self.dock_active() => self.dock_plugin_settings(),
            Some("settings") => Task::done(Message::SettingsPage("section/dock/enabled")),
            _ => Task::none(),
        };
        if !self.dock.search_state.is_open() {
            self.dock.search_item = None;
        }
        update.finish(action)
    }
}
