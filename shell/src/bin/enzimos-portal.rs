//! XDG Desktop Portal dialogs hosted by enzUI.

mod portal_print;
#[path = "enzimos-portal/scan.rs"]
mod scan;

use enzui_core::atomic_state;
use enzui_core::context_menu::{InvocationKind, Point as MenuPoint};
use enzui_core::file_browser::{FileBrowserModel, FileEntry, SortKey};
use enzui_core::menu_model::{MenuEntryModel, MenuModel};
use enzui_core::theme_file::integration::{ThemeEvent, ThemeIntegration};
use enzui_icons::file_type::FileTypeTable;
use enzimos_shell::arm_delay::ArmGate;
use enzimos_shell::chooser_places::{self as places, Place};
use enzimos_shell::desktop_portal::{
    self, AccessAnswer, AccessRequest, Event, Kind, Outcome, PortalDialogAnswer, PortalDialogKind,
    Request,
};
use enzimos_shell::drives;
use enzimos_shell::i18n::{self, tr};
use enzimos_shell::system_dialog;
use enzimos_shell::tr;
use enzui_theme::EnzTheme;
use enzui_widgets::app_chooser::AppChooserEvent;
use enzui_widgets::context_menu_host::{
    ContextMenuEvent, ContextMenuState, apply_event, enz_optional_point_context_menu_host,
};
use enzui_widgets::app_shell::{ShellLayout, ShellTokens, enz_app_shell, enz_app_shell_sized, enz_window_settings};
use enzui_widgets::nav_split::NavSplitState;
use enzui_widgets::title_bar::enz_title_bar;
use enzui_widgets::title_bar_gesture::WindowCommand;
use enzui_widgets::{
    breadcrumb::{
        BreadcrumbEditEvent, BreadcrumbTokens, edit_focus_operation,
        enz_breadcrumb,
    },
    button::{ButtonKind, enz_button},
    file_browser::{
        DEFAULT_COLUMNS, FileBrowserView, FileColumn, enz_file_browser, list_row_height,
    },
    scroll_view::ScrollTranslation,
    search_field::enz_search_field,
    text::{TextSize, enz_text},
    text_field::enz_text_field,
    toolbar_icon::enz_toolbar_icon,
};
use iced::widget::{Space, column, container, row};
use iced::{Alignment, Element, Length, Subscription, Task, window};
use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot};

#[path = "enzimos-portal/parent.rs"]
mod parent;
#[path = "enzimos-portal/prompt.rs"]
mod prompt;

// Some events carry one-shot reply channels.
#[derive(Clone, Debug)]
struct Incoming(Arc<Mutex<Option<Event>>>);

#[derive(Clone, Debug)]
enum Message {
    Portal(Incoming),
    Theme(Box<ThemeEvent>),
    ChooserParent(window::Id, Option<Arc<parent::ParentLease>>),
    ConsentParent(window::Id, Option<Arc<parent::ParentLease>>),
    Prompt(window::Id, prompt::Action),
    PromptParent(window::Id, Option<Arc<parent::ParentLease>>),
    PromptToken(window::Id, String, Option<String>),
    PromptEscape(window::Id),
    Go(window::Id, PathBuf),
    Up(window::Id),
    Activate(window::Id, PathBuf),
    Select(window::Id, PathBuf),
    Click(
        window::Id,
        PathBuf,
        Option<iced::Point>,
        iced::keyboard::Modifiers,
    ),
    Sort(window::Id, SortKey),
    Name(window::Id, String),
    Filter(window::Id, Option<usize>),
    Hidden(window::Id),
    Accept(window::Id),
    Replace(window::Id),
    Cancel(window::Id),
    Closed(window::Id),
    Key(window::Id, iced::keyboard::Key, iced::keyboard::Modifiers),
    Grant(window::Id, bool),
    Scan(window::Id, scan::Action),
    PrintAccept(window::Id),
    PrintEdit(window::Id, portal_print::Edit),
    PrintSurface(window::Id, portal_print::Surface),
    Choice(window::Id, usize, bool),
    Query(window::Id, String),
    SearchSubmit(window::Id),
    FileChoice(window::Id, usize, String),
    Refresh(window::Id),
    Listed(window::Id, u64, Arc<Result<Listing, std::io::ErrorKind>>),
    Places(window::Id, Places),
    Typed(window::Id, u64, Typed),
    /// The answer to a question, with the files whose replacement was confirmed.
    Checked(window::Id, u64, Vec<PathBuf>, Result<Check, String>),
    /// A new folder to open, or nothing after a rename.
    Changed(window::Id, Result<Option<PathBuf>, String>),
    Resized(window::Id, iced::Size),
    DismissReplace(window::Id),
    ReplaceFocus(
        window::Id,
        enzui_widgets::confirm_dialog::ConfirmDialogEvent,
    ),
    PathEdit(window::Id, BreadcrumbEditEvent),
    Crumb(window::Id, usize),
    NewFolder(window::Id, Option<String>),
    CreateFolder(window::Id),
    Recent(window::Id),
    Grid(window::Id),
    Context(window::Id, PathBuf, iced::Point),
    Menu(window::Id, ContextMenuEvent),
    RenameDraft(window::Id, String),
    Rename(window::Id),
    CopyDone(window::Id, bool),
    DriveTick,
    DriveList(Option<Vec<drives::Mounted>>),
    DriveAction(window::Id, String, bool),
    /// The folder to open, or the one an ejected drive was mounted at.
    DriveDone(window::Id, Option<PathBuf>, Result<Option<PathBuf>, String>),
    Shown(window::Id),
    Focused(window::Id),
    Armed,
    Window(window::Id, WindowCommand),
    Sidebar(window::Id, NavSplitState),
}

const RENAME: &str = "chooser-rename";
const NAME: &str = "chooser-name";
const PATH_BAR: &str = "chooser-path";
const LIST: &str = "chooser-list";
const TILE_SIZE: f32 = 84.0;
const SEARCH: &str = "chooser-search";
const NEW_FOLDER: &str = "chooser-new-folder";
const IMAGE_EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "webp", "gif", "bmp"];

struct FileMenu {
    path: PathBuf,
    model: MenuModel,
    state: ContextMenuState,
}

/// A folder as read from disk. Reading waits for as long as the drive or
/// server behind it takes, so it never happens on the UI thread, which all
/// apps' dialogs share.
#[derive(Debug)]
struct Listing {
    folder: PathBuf,
    model: FileBrowserModel,
    sensitive: bool,
    /// Whether files can be saved here, and those here that are read-only.
    writable: bool,
    locked: HashSet<PathBuf>,
}

#[derive(Clone, Debug)]
enum Places {
    Standard(Vec<Place>),
    Pinned(Vec<Place>),
    Devices(Vec<Place>),
    Clock24h(bool),
}

/// What a typed path leads to.
#[derive(Clone, Debug)]
enum Typed {
    Folder(PathBuf),
    File(PathBuf),
    /// Only the folder it would be in exists.
    New(PathBuf),
    Missing(PathBuf),
}

#[derive(Clone, Debug)]
enum Check {
    Folder(PathBuf),
    Ready { paths: Vec<PathBuf>, existing: Vec<PathBuf> },
}

struct Dialog {
    request: Request,
    reply: Option<oneshot::Sender<Outcome>>,
    folder: PathBuf,
    /// Folders to open instead when `folder` is not there.
    fallbacks: Vec<PathBuf>,
    model: FileBrowserModel,
    selected: Vec<PathBuf>,
    anchor: Option<PathBuf>,
    load_id: u64,
    loading: bool,
    reading: Option<iced::task::Handle>,
    /// The typed path or choice being looked at, which any later input drops.
    question_id: u64,
    question: Option<iced::task::Handle>,
    /// A folder is being made or an entry renamed.
    changing: Option<iced::task::Handle>,
    places: Option<iced::task::Handle>,
    listing_error: Option<std::io::ErrorKind>,
    size: iced::Size,
    cursor: Option<PathBuf>,
    last_click: Option<(PathBuf, iced::advanced::mouse::Click)>,
    scroll: ScrollTranslation,
    viewport_height: Cell<f32>,
    grid_columns: Cell<usize>,
    parent: Option<Arc<parent::ParentLease>>,
    name: String,
    filter: Option<usize>,
    notice: Option<String>,
    replacing: Vec<PathBuf>,
    replace_state: enzui_core::confirm::ConfirmState,
    query: String,
    editing: Option<String>,
    new_folder: Option<String>,
    menu: Option<FileMenu>,
    renaming: Option<(PathBuf, String)>,
    recent: bool,
    grid: bool,
    standard: Vec<Place>,
    pinned: Vec<Place>,
    devices: Vec<Place>,
    sensitive: bool,
    writable: bool,
    locked: HashSet<PathBuf>,
    clock_24h: bool,
    gate: ArmGate,
    nav: NavSplitState,
}

struct Consent {
    request: AccessRequest,
    reply: Option<oneshot::Sender<AccessAnswer>>,
    parent: Option<Arc<parent::ParentLease>>,
    gate: ArmGate,
}

impl Consent {
    fn answer(&self, granted: bool) -> AccessAnswer {
        AccessAnswer {
            granted,
            choices: self
                .request
                .choices
                .iter()
                .map(|choice| (choice.id.clone(), choice.checked))
                .collect(),
        }
    }
}

struct App {
    dialogs: HashMap<window::Id, Dialog>,
    consents: HashMap<window::Id, Consent>,
    /// Access requests waiting for the prompt on screen. Each prompt holds the
    /// pointer and keyboard while it is shown, so a second one stacked above
    /// it could not be answered.
    waiting_access: VecDeque<(AccessRequest, oneshot::Sender<AccessAnswer>)>,
    scans: HashMap<window::Id, scan::Dialog>,
    prints: HashMap<window::Id, portal_print::Dialog>,
    print_parent_protocol: Option<portal_print::ParentProtocol>,
    prompts: HashMap<window::Id, prompt::Prompt>,
    measurer: std::cell::OnceCell<Option<Measurer>>,
    closed: std::collections::HashSet<u64>,
    themes: ThemeIntegration,
    last_folder: Option<PathBuf>,
    folder_state: Option<PathBuf>,
    size_state: Option<PathBuf>,
    chooser_size: iced::Size,
    drives: Option<Vec<drives::Mounted>>,
    drives_loading: bool,
}

fn home() -> PathBuf {
    places::home()
}

fn last_folder_path() -> Option<PathBuf> {
    atomic_state::xdg_state_path("enzimos", "chooser-folder")
        .ok()
        .flatten()
}

fn name_stem_end(name: &str) -> usize {
    Path::new(name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map_or(name.len(), str::len)
}

fn operate(
    window: window::Id,
    operation: impl iced::advanced::widget::Operation + 'static,
) -> Task<Message> {
    iced_runtime::task::effect(iced_runtime::Action::widget_in(window, operation))
}

fn focus(window: window::Id, id: iced::widget::Id) -> Task<Message> {
    operate(
        window,
        iced::advanced::widget::operation::focusable::focus(id),
    )
}

fn focus_name(window: window::Id, name: &str) -> Task<Message> {
    use iced::advanced::{text::Position, widget::operation::text_input::select_range};
    let id = iced::widget::Id::new(NAME);
    focus(window, id.clone()).chain(operate(
        window,
        select_range(
            id,
            Position { line: 0, index: 0 },
            Position {
                line: 0,
                index: name_stem_end(name),
            },
        ),
    ))
}

fn tile_size() -> f32 {
    enzui_theme::text_scale::effective().apply_px(TILE_SIZE)
}

fn scroll_to(window: window::Id, y: f32) -> Task<Message> {
    use iced::advanced::widget::operation::{
        Animation,
        scrollable::{AbsoluteOffset, scroll_to},
    };
    operate(
        window,
        scroll_to(
            iced::widget::Id::new(LIST),
            AbsoluteOffset {
                x: Some(0.0),
                y: Some(y),
            },
            Animation::Instant,
        ),
    )
}

fn image_for(entry: &FileEntry, height: f32) -> Option<Element<'static, Message>> {
    (!entry.is_navigable()
        && entry.size <= 16 << 20
        && entry
            .extension()
            .is_some_and(|ext| IMAGE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())))
    .then(|| {
        iced::widget::image(iced::widget::image::Handle::from_path(&entry.path))
            .content_fit(iced::ContentFit::Contain)
            .width(Length::Fill)
            .height(Length::Fixed(height))
            .into()
    })
}

impl Dialog {
    fn new(request: Request, reply: oneshot::Sender<Outcome>, last_folder: Option<&Path>) -> Self {
        let mut fallbacks: Vec<_> = [
            request.current_file.as_deref().and_then(Path::parent),
            request.current_folder.as_deref(),
            last_folder,
        ]
        .into_iter()
        .flatten()
        .map(Path::to_path_buf)
        .chain([home()])
        .collect();
        let folder = fallbacks.remove(0);
        let name = request
            .current_file
            .as_ref()
            .and_then(|f| f.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .or_else(|| request.current_name.clone())
            .unwrap_or_default();
        let filter = request
            .current_filter
            .or_else(|| (!request.filters.is_empty()).then_some(0));
        Self {
            request,
            reply: Some(reply),
            folder,
            fallbacks,
            model: FileBrowserModel::new(),
            selected: Vec::new(),
            anchor: None,
            load_id: 0,
            loading: false,
            reading: None,
            question_id: 0,
            question: None,
            changing: None,
            places: None,
            listing_error: None,
            size: default_chooser_size(),
            cursor: None,
            last_click: None,
            scroll: ScrollTranslation::new(),
            viewport_height: Cell::new(0.0),
            grid_columns: Cell::new(1),
            parent: None,
            name,
            filter,
            notice: None,
            replacing: Vec::new(),
            replace_state: enzui_core::confirm::ConfirmState::new(None),
            query: String::new(),
            editing: None,
            new_folder: None,
            menu: None,
            renaming: None,
            recent: false,
            grid: false,
            standard: Vec::new(),
            pinned: Vec::new(),
            devices: Vec::new(),
            sensitive: false,
            writable: true,
            locked: HashSet::new(),
            clock_24h: false,
            gate: ArmGate::default(),
            nav: NavSplitState::new(),
        }
    }

    fn title(&self) -> String {
        let request = &self.request;
        if !request.title.is_empty() {
            return request.title.clone();
        }
        match request.kind {
            Kind::Open if request.directory => tr("shell-choose-a-folder"),
            Kind::Open if request.multiple => tr("shell-open-files"),
            Kind::Open => tr("shell-open-a-file"),
            Kind::Save => tr("shell-save-as"),
            Kind::SaveFiles => tr("shell-choose-where-to-save"),
        }
        .to_owned()
    }

    fn save_filter(&self) -> Option<&desktop_portal::Filter> {
        self.filter.and_then(|idx| self.request.filters.get(idx))
    }

    fn picks_folders(&self) -> bool {
        self.request.directory || self.request.kind == Kind::SaveFiles
    }

    fn drop_question(&mut self) {
        self.question_id += 1;
        self.question = None;
    }

    fn load(&mut self, window: window::Id) -> Task<Message> {
        self.drop_question();
        self.load_id += 1;
        self.loading = true;
        self.listing_error = None;
        self.notice = None;
        self.sensitive = false;
        self.writable = true;
        self.locked.clear();
        self.cursor = None;
        self.anchor = None;
        self.last_click = None;
        self.selected.clear();
        self.replacing.clear();
        self.renaming = None;
        self.menu = None;
        self.model.set_classified_entries(Vec::new());
        let id = self.load_id;
        let folders: Vec<_> = std::iter::once(self.folder.clone())
            .chain(self.fallbacks.iter().cloned())
            .collect();
        let recent = self.recent;
        let folders_only = self.picks_folders();
        let saving = self.request.kind != Kind::Open;
        let filter = self
            .filter
            .and_then(|i| self.request.filters.get(i))
            .cloned();
        let model = self.model.clone();
        let lane = if recent { PathBuf::from("recent") } else { self.folder.clone() };
        let task = off_thread(
            lane,
            move || read_listing(model, folders, recent, folders_only, saving, filter.as_ref()),
            move |listing| Message::Listed(window, id, Arc::new(listing)),
        );
        held(&mut self.reading, task)
    }

    fn apply_listing(&mut self, id: u64, listing: &Result<Listing, std::io::ErrorKind>) {
        if id != self.load_id {
            return;
        }
        self.loading = false;
        match listing {
            Ok(listing) => {
                self.folder.clone_from(&listing.folder);
                self.fallbacks.clear();
                self.sensitive = listing.sensitive;
                self.writable = listing.writable;
                self.locked.clone_from(&listing.locked);
                let mut model = listing.model.clone();
                if model.show_hidden() != self.model.show_hidden() {
                    model.set_show_hidden(self.model.show_hidden());
                }
                if model.query() != self.model.query() {
                    model.set_query(self.query.clone());
                }
                if (model.sort_key(), model.direction())
                    != (self.model.sort_key(), self.model.direction())
                {
                    model.set_sort(self.model.sort_key(), self.model.direction());
                }
                self.model = model;
                self.select_search_match();
            }
            Err(error) => self.listing_error = Some(*error),
        }
    }

    fn select_search_match(&mut self) {
        if self.query.is_empty() {
            return;
        }
        if let Some(path) = self.model.visible().first().map(|entry| entry.path.clone()) {
            if self.request.kind == Kind::Save {
                self.cursor = Some(path);
            } else {
                self.select(path, false);
            }
        }
    }

    fn is_folder(&self, path: &Path) -> bool {
        self.model.entry_at(path).is_some_and(FileEntry::is_navigable)
    }

    fn outcome(&self, paths: Vec<PathBuf>, replace: bool) -> Outcome {
        Outcome::Chosen {
            replace,
            paths,
            filter: self.filter,
            choices: self
                .request
                .choices
                .iter()
                .map(|choice| (choice.id.clone(), choice.value.clone()))
                .collect(),
        }
    }

    fn select_all(&mut self) {
        self.drop_question();
        let folders = self.request.directory;
        self.selected = self
            .model
            .visible()
            .into_iter()
            .filter(|entry| entry.is_navigable() == folders)
            .map(|entry| entry.path.clone())
            .collect();
        self.cursor = self.selected.first().cloned();
        self.anchor = self.cursor.clone();
        self.last_click = None;
    }

    fn select_click(&mut self, path: PathBuf, modifiers: iced::keyboard::Modifiers) {
        if self.request.multiple && modifiers.shift() {
            let entries = self.model.visible();
            let clicked = entries.iter().position(|entry| entry.path == path);
            let anchor = self
                .anchor
                .as_ref()
                .and_then(|path| entries.iter().position(|entry| entry.path == *path));
            if let (Some(clicked), Some(anchor)) = (clicked, anchor) {
                let mut selected = if modifiers.command() {
                    self.selected.iter().cloned().collect::<HashSet<_>>()
                } else {
                    HashSet::new()
                };
                selected.extend(
                    entries[clicked.min(anchor)..=clicked.max(anchor)]
                        .iter()
                        .filter(|entry| entry.is_navigable() == self.request.directory)
                        .map(|entry| entry.path.clone()),
                );
                self.selected = entries
                    .into_iter()
                    .filter(|entry| selected.contains(&entry.path))
                    .map(|entry| entry.path.clone())
                    .collect();
                self.cursor = Some(path);
                return;
            }
        }
        self.select(path, modifiers.command());
    }

    fn select(&mut self, path: PathBuf, extend: bool) {
        self.drop_question();
        self.replacing.clear();
        self.notice = None;
        self.cursor = Some(path.clone());
        self.anchor = Some(path.clone());
        if self.request.multiple && extend && (!self.is_folder(&path) || self.request.directory) {
            if let Some(index) = self.selected.iter().position(|selected| *selected == path) {
                self.selected.remove(index);
            } else {
                self.selected.push(path);
            }
        } else {
            if self.request.kind == Kind::Save && !self.is_folder(&path) {
                self.name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
            }
            self.selected = vec![path];
        }
    }

    fn open_menu(&mut self, path: PathBuf, at: iced::Point) {
        let mut state = ContextMenuState::closed();
        state.open(InvocationKind::Pointer(MenuPoint::new(at.x, at.y)));
        let model = MenuModel::new(vec![
            MenuEntryModel::command("open", tr("shell-open")),
            MenuEntryModel::command("rename", tr("shell-chooser-rename")),
            MenuEntryModel::command("copy", tr("shell-chooser-copy-path")),
            MenuEntryModel::separator("file-actions"),
            MenuEntryModel::command("new", tr("shell-new-folder")).enabled(!self.recent),
            MenuEntryModel::command(
                "hidden",
                if self.model.show_hidden() {
                    tr("shell-hide-hidden-files")
                } else {
                    tr("shell-show-hidden-files")
                },
            ),
        ]);
        self.last_click = None;
        self.menu = Some(FileMenu { path, model, state });
    }

    fn double_click(&mut self, path: &Path, position: iced::Point) -> bool {
        use iced::advanced::mouse::{Button, Click, click::Kind};
        let previous = self.last_click.take().filter(|(last, _)| last == path);
        let click = Click::new(position, Button::Left, previous.map(|(_, click)| click));
        if click.kind() == Kind::Double {
            true
        } else {
            self.last_click = Some((path.to_path_buf(), click));
            false
        }
    }

    fn move_cursor(&mut self, key: iced::keyboard::key::Named) -> Option<f32> {
        use iced::keyboard::key::Named;
        let entries = self.model.visible();
        let columns = if self.grid {
            self.grid_columns.get()
        } else {
            1
        };
        let current = self
            .cursor
            .as_ref()
            .and_then(|p| entries.iter().position(|e| &e.path == p));
        let index = match (key, current) {
            (Named::Home, _) => 0,
            (Named::End, _) => entries.len().checked_sub(1)?,
            (Named::ArrowDown, Some(i)) => i + columns,
            (Named::ArrowUp, Some(i)) => i.saturating_sub(columns),
            (Named::ArrowRight, Some(i)) if self.grid => i + 1,
            (Named::ArrowLeft, Some(i)) if self.grid => i.saturating_sub(1),
            (_, Some(_)) => return None,
            (_, None) => 0,
        }
        .min(entries.len().checked_sub(1)?);
        let path = entries[index].path.clone();
        self.last_click = None;
        if self.request.multiple {
            self.cursor = Some(path);
            self.replacing.clear();
        } else {
            self.select(path, false);
        }
        let row_height = if self.grid {
            tile_size() + 8.0
        } else {
            list_row_height()
        };
        let y = (index / columns) as f32 * row_height;
        let view = self.viewport_height.get();
        let offset = self.scroll.get().y;
        Some(offset.clamp((y + row_height - view).clamp(0.0, y), y))
    }

    fn go(&mut self, window: window::Id, folder: PathBuf) -> Task<Message> {
        self.folder = folder;
        self.changing = None;
        self.fallbacks.clear();
        self.recent = false;
        self.query.clear();
        self.model.set_query("");
        self.new_folder = None;
        Task::batch([self.load(window), scroll_to(window, 0.0)])
    }

    fn go_typed(&mut self, window: window::Id, typed: &str) -> Task<Message> {
        let Some(path) = places::resolve(typed, &self.folder, &home()) else {
            return Task::none();
        };
        self.drop_question();
        let id = self.question_id;
        let task = off_thread(
            path.clone(),
            move || {
                if path.is_dir() {
                    Typed::Folder(path)
                } else if !path.parent().is_some_and(Path::is_dir) {
                    Typed::Missing(path)
                } else if path.is_file() {
                    Typed::File(path)
                } else {
                    Typed::New(path)
                }
            },
            move |typed| Message::Typed(window, id, typed),
        );
        held(&mut self.question, task)
    }

    /// Opens what was typed, and tells whether that was a file to choose.
    fn open_typed(&mut self, window: window::Id, typed: Typed) -> (Task<Message>, bool) {
        let is_file = matches!(typed, Typed::File(_));
        let path = match typed {
            Typed::Folder(path) => return (self.go(window, path), false),
            Typed::Missing(path) => {
                self.notice =
                    Some(tr!("shell-doesn-t-exist", "arg0" => format!("{:}", path.display())));
                return (Task::none(), false);
            }
            Typed::File(path) | Typed::New(path) => path,
        };
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return (Task::none(), false);
        };
        let name = name.to_string_lossy().into_owned();
        let load = self.go(window, parent.to_path_buf());
        match self.request.kind {
            Kind::Save => {
                self.name = name;
                (load, false)
            }
            Kind::Open if is_file && !self.picks_folders() => {
                self.selected = vec![path];
                (load, true)
            }
            _ => {
                self.notice = Some(tr!("shell-isn-t-here", "arg0" => name));
                (load, false)
            }
        }
    }

    fn retain_visible_selection(&mut self) {
        let visible: std::collections::HashSet<_> = self
            .model
            .visible()
            .into_iter()
            .map(|entry| &entry.path)
            .collect();
        self.selected.retain(|path| visible.contains(path));
        if self
            .cursor
            .as_ref()
            .is_some_and(|path| !visible.contains(path))
        {
            self.cursor = None;
        }
        self.last_click = None;
    }

    fn create_folder(&mut self, window: window::Id) -> Task<Message> {
        let Some(name) = self.new_folder.clone() else {
            return Task::none();
        };
        if let Some(problem) = self.folder_name_problem(&name) {
            self.notice = Some(problem.into());
            return Task::none();
        }
        if self.changing.is_some() {
            return Task::none();
        }
        let path = self.folder.join(name.trim());
        let task = off_thread(
            self.folder.clone(),
            move || match std::fs::create_dir(&path) {
                Ok(()) => Ok(Some(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    Err(tr("shell-something-with-this-name-is-already-here").into())
                }
                Err(error) => Err(
                    tr!("shell-the-folder-could-not-be-made", "arg0" => format!("{:}", error.kind())),
                ),
            },
            move |result| Message::Changed(window, result),
        );
        held(&mut self.changing, task)
    }

    fn folder_name_problem(&self, name: &str) -> Option<&'static str> {
        places::folder_name_problem(name, |name| {
            self.model.entry_at(&self.folder.join(name)).is_some()
        })
    }

    fn answer(&mut self, outcome: Outcome) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.send(outcome);
        }
    }

    fn can_accept(&self) -> bool {
        if self.loading {
            return false;
        }
        match self.request.kind {
            Kind::Open if self.request.directory => self.listing_error.is_none(),
            Kind::Open => {
                self.selected.len() > 1
                    || self.selected.first().is_some_and(|path| self.is_file(path))
            }
            Kind::Save | Kind::SaveFiles => self.choice().is_ok(),
        }
    }

    /// A selected path outside the listing was typed, and is a file.
    fn is_file(&self, path: &Path) -> bool {
        self.model
            .entry_at(path)
            .is_none_or(|entry| !entry.is_navigable() && !entry.is_broken_link())
    }

    fn selection_in_display_order(&self, folders: bool) -> Vec<PathBuf> {
        if let [path] = self.selected.as_slice() {
            let wanted = if folders { self.is_folder(path) } else { self.is_file(path) };
            return wanted.then(|| path.clone()).into_iter().collect();
        }
        let selected: HashSet<_> = self.selected.iter().collect();
        self.model
            .visible()
            .into_iter()
            .filter(|entry| entry.is_navigable() == folders && !entry.is_broken_link())
            .filter(|entry| selected.contains(&entry.path))
            .map(|entry| entry.path.clone())
            .collect()
    }

    fn choice(&self) -> Result<Vec<PathBuf>, String> {
        match self.request.kind {
            Kind::Open if self.request.directory => {
                let paths = self.selection_in_display_order(true);
                Ok(if paths.is_empty() {
                    vec![self.folder.clone()]
                } else {
                    paths
                })
            }
            Kind::Open => {
                let files = self.selection_in_display_order(false);
                if files.is_empty() {
                    Err(tr("shell-choose-a-file-first").into())
                } else {
                    Ok(files)
                }
            }
            Kind::Save => {
                let name = self.name.trim();
                if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
                    return Err(tr("shell-type-a-file-name-without-slashes").into());
                }
                let suggested = self
                    .request
                    .current_file
                    .as_ref()
                    .and_then(|f| f.file_name())
                    .and_then(|n| n.to_str())
                    .or(self.request.current_name.as_deref());
                let name = dedupe_suggested_extension(name, suggested);
                let raw = self.folder.join(name);
                let path = if self.is_folder(&raw) {
                    raw
                } else {
                    self.folder.join(save_name(name, self.save_filter(), false))
                };
                self.savable(vec![path])
            }
            Kind::SaveFiles => self.savable(
                self.request
                    .files
                    .iter()
                    .map(|name| self.folder.join(name))
                    .collect(),
            ),
        }
    }

    fn savable(&self, targets: Vec<PathBuf>) -> Result<Vec<PathBuf>, String> {
        if !self.writable {
            return Err(tr("shell-you-can-t-save-in-this-folder-choose-another-one").into());
        }
        match targets.iter().find(|target| self.locked.contains(*target)) {
            Some(locked) => Err(read_only(locked)),
            None => Ok(targets),
        }
    }

    /// Looks at the chosen paths once more before they are handed to the app.
    fn check(&mut self, window: window::Id, confirmed: Vec<PathBuf>) -> Task<Message> {
        let kind = self.request.kind;
        if kind != Kind::Open && self.loading {
            return Task::none();
        }
        let paths = match self.choice() {
            Ok(paths) => paths,
            Err(notice) => {
                self.notice = Some(notice);
                return Task::none();
            }
        };
        self.drop_question();
        let id = self.question_id;
        let folder = self.folder.clone();
        let directory = self.request.directory;
        let task = off_thread(
            folder.clone(),
            move || check(kind, directory, &folder, paths),
            move |result| Message::Checked(window, id, confirmed.clone(), result),
        );
        held(&mut self.question, task)
    }
}

/// Runs `work`, which touches the file system, away from the UI thread.
/// Work in the same `lane` runs one at a time, so a folder that never answers
/// holds one thread however often it is opened.
fn off_thread<T: Send + 'static>(
    lane: PathBuf,
    work: impl FnOnce() -> T + Send + 'static,
    message: impl Fn(T) -> Message + Send + 'static,
) -> Task<Message> {
    type Lanes = HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>;
    static LANES: std::sync::LazyLock<Mutex<Lanes>> = std::sync::LazyLock::new(Mutex::default);
    let lane = {
        let mut lanes = LANES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        lanes.retain(|_, lane| Arc::strong_count(lane) > 1);
        Arc::clone(lanes.entry(lane).or_default())
    };
    Task::future(async move {
        let turn = lane.lock_owned().await;
        tokio::task::spawn_blocking(move || {
            let _turn = turn;
            work()
        })
        .await
    })
    .then(move |done| done.map_or_else(|_| Task::none(), |value| Task::done(message(value))))
}

/// Keeps `task` in `slot`; whatever was there, or still waits when the window
/// closes, is dropped.
fn held(slot: &mut Option<iced::task::Handle>, task: Task<Message>) -> Task<Message> {
    let (task, handle) = task.abortable();
    *slot = Some(handle.abort_on_drop());
    task
}

fn read_places(window: window::Id) -> Task<Message> {
    let places = |lane: &str, read: fn() -> Places| {
        off_thread(lane.into(), read, move |places| Message::Places(window, places))
    };
    Task::batch([
        places("standard", || Places::Standard(places::user_folders())),
        places("pinned", pinned_folders),
        places("devices", || Places::Devices(places::devices())),
        places("clock", || {
            let settings = enzimos_shell::settings::Store::from_environment()
                .and_then(|store| store.load().ok())
                .unwrap_or_default();
            Places::Clock24h(settings.session.clock_24h)
        }),
    ])
}

fn check(
    kind: Kind,
    directory: bool,
    folder: &Path,
    mut paths: Vec<PathBuf>,
) -> Result<Check, String> {
    if kind == Kind::Open {
        paths.retain(|path| if directory { path.is_dir() } else { path.is_file() });
        if paths.is_empty() {
            return Err(if directory {
                tr!("shell-doesn-t-exist", "arg0" => folder.display().to_string())
            } else {
                tr("shell-choose-a-file-first").into()
            });
        }
        return Ok(Check::Ready { paths, existing: Vec::new() });
    }
    if kind == Kind::Save && paths[0].is_dir() {
        return Ok(Check::Folder(paths.remove(0)));
    }
    if !can_write(folder) {
        return Err(tr("shell-you-can-t-save-in-this-folder-choose-another-one").into());
    }
    let existing: Vec<_> = paths.iter().filter(|path| path.exists()).cloned().collect();
    match existing.iter().find(|path| !can_write(path)) {
        Some(locked) => Err(read_only(locked)),
        None => Ok(Check::Ready { paths, existing }),
    }
}

fn can_write(path: &Path) -> bool {
    rustix::fs::access(path, rustix::fs::Access::WRITE_OK).is_ok()
}

fn read_only(path: &Path) -> String {
    tr!("shell-is-read-only", "arg0" => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
}

fn mount_points() -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStrExt;

    let info = std::fs::read("/proc/self/mountinfo").unwrap_or_default();
    let mut mounts: Vec<_> = info
        .split(|&b| b == b'\n')
        .filter_map(|line| line.split(|&b| b == b' ').nth(4))
        .map(|mut field| {
            let mut path = Vec::new();
            while let Some((&byte, rest)) = field.split_first() {
                field = rest;
                if byte == b'\\'
                    && let [a @ b'0'..=b'3', b @ b'0'..=b'7', c @ b'0'..=b'7', tail @ ..] = field
                {
                    path.push((a - b'0') * 64 + (b - b'0') * 8 + (c - b'0'));
                    field = tail;
                } else {
                    path.push(byte);
                }
            }
            PathBuf::from(std::ffi::OsStr::from_bytes(&path))
        })
        .collect();
    mounts.sort_unstable_by_key(|path| std::cmp::Reverse(path.as_os_str().len()));
    mounts
}

// A stat on a disconnected mount can wait indefinitely. Share one worker
// per mount across dialogs and discard queued work after its deadline.
fn on_mount(mount: PathBuf, deadline: std::time::Instant, work: impl FnOnce() + Send + 'static) {
    use std::sync::{LazyLock, PoisonError};
    type Jobs = VecDeque<(std::time::Instant, Box<dyn FnOnce() + Send>)>;
    static QUEUES: LazyLock<Mutex<HashMap<PathBuf, Jobs>>> = LazyLock::new(Mutex::default);

    let mut queues = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(queue) = queues.get_mut(&mount) {
        queue.retain(|(until, _)| *until > std::time::Instant::now());
        queue.push_back((deadline, Box::new(work)));
        return;
    }
    queues.insert(mount.clone(), Jobs::new());
    std::thread::spawn(move || {
        work();
        loop {
            let mut queues = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
            let Some((until, next)) = queues.get_mut(&mount).and_then(VecDeque::pop_front) else {
                queues.remove(&mount);
                return;
            };
            drop(queues);
            if until > std::time::Instant::now() {
                next();
            }
        }
    });
}

/// Runs `probe` on the mount `path` leads to. Links are read on the mount
/// that holds them, so a link onto a stalled mount holds up only that mount.
fn probe_at(
    path: PathBuf,
    links: usize,
    mounts: Arc<Vec<PathBuf>>,
    deadline: std::time::Instant,
    probe: Box<dyn FnOnce() + Send>,
) {
    let mount = mounts.iter().find(|m| path.starts_with(m)).cloned().unwrap_or_default();
    on_mount(mount.clone(), deadline, move || {
        let mut at = mount.clone();
        let mut rest = path.strip_prefix(&mount).unwrap_or(&path).components();
        while let Some(part) = rest.next() {
            let folder = at.clone();
            at.push(part);
            if let Ok(target) = std::fs::read_link(&at) {
                if links > 0 {
                    let mut next = PathBuf::new();
                    for part in folder.join(target).join(rest.as_path()).components() {
                        match part {
                            std::path::Component::ParentDir => {
                                next.pop();
                            }
                            part => next.push(part),
                        }
                    }
                    probe_at(next, links - 1, mounts, deadline, probe);
                }
                return;
            }
        }
        probe();
    });
}

fn available<T: Send + 'static>(
    paths: Vec<PathBuf>,
    probe: impl Fn(PathBuf) -> Option<T> + Send + Sync + 'static,
) -> Vec<T> {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let mounts = Arc::new(mount_points());
    let deadline = Instant::now() + Duration::from_millis(300);
    let probe = Arc::new(probe);
    let (tx, rx) = mpsc::channel();
    for (index, path) in paths.into_iter().enumerate() {
        let (probe, tx) = (Arc::clone(&probe), tx.clone());
        let work = {
            let path = path.clone();
            move || {
                if let Some(value) = probe(path) {
                    let _ = tx.send((index, value));
                }
            }
        };
        probe_at(path, 16, Arc::clone(&mounts), deadline, Box::new(work));
    }
    drop(tx);
    let mut found = Vec::new();
    while let Ok(item) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        found.push(item);
    }
    found.sort_unstable_by_key(|(index, _)| *index);
    found.into_iter().map(|(_, item)| item).collect()
}

fn pinned_folders() -> Places {
    let mut pins = places::pin_candidates(&places::user_folders());
    let paths = pins.iter().map(|place| place.path.clone()).collect();
    let invalid = available(paths, |path| match std::fs::metadata(&path) {
        Ok(meta) => (!meta.is_dir()).then_some(path),
        Err(error) => {
            use std::io::ErrorKind::{NotADirectory, NotFound};
            matches!(error.kind(), NotFound | NotADirectory).then_some(path)
        }
    });
    pins.retain(|place| !invalid.contains(&place.path));
    Places::Pinned(pins)
}

struct EntryInfo {
    path: PathBuf,
    link: std::fs::Metadata,
    target: Option<std::fs::Metadata>,
}

fn entry_info(path: PathBuf) -> Option<EntryInfo> {
    let link = std::fs::symlink_metadata(&path).ok()?;
    let target = link.is_symlink().then(|| std::fs::metadata(&path).ok()).flatten();
    Some(EntryInfo { path, link, target })
}

fn read_listing(
    mut model: FileBrowserModel,
    mut folders: Vec<PathBuf>,
    recent: bool,
    folders_only: bool,
    saving: bool,
    filter: Option<&desktop_portal::Filter>,
) -> Result<Listing, std::io::ErrorKind> {
    let index = if recent {
        0
    } else {
        folders.iter().position(|folder| folder.is_dir()).unwrap_or(0)
    };
    let folder = folders.swap_remove(index);
    let mut locked = HashSet::new();
    let paths: Box<dyn Iterator<Item = EntryInfo>> = if recent {
        Box::new(available(places::recent_paths(), |path| {
            let info = entry_info(path)?;
            info.target.as_ref().unwrap_or(&info.link).is_file().then_some(info)
        }).into_iter())
    } else {
        Box::new(
            std::fs::read_dir(&folder)
                .map_err(|err| err.kind())?
                .filter_map(|entry| entry_info(entry.ok()?.path())),
        )
    };
    let table = FileTypeTable::host();
    let entries = paths
        .filter_map(|EntryInfo { path, link, target }| {
            let name = path.file_name()?.to_string_lossy().into_owned();
            let metadata = target.as_ref().unwrap_or(&link);
            let mut entry = if metadata.is_dir() {
                FileEntry::directory(path, name)
            } else if link.is_symlink() && target.is_none() {
                FileEntry::symlink(path, name, 0)
            } else {
                FileEntry::file(path, name, metadata.len())
            };
            entry.classify(table);
            if saving && !entry.is_navigable() && !can_write(&entry.path) {
                locked.insert(entry.path.clone());
            }
            if !entry.is_navigable()
                && (folders_only
                    || filter
                        .is_some_and(|filter| !filter.accepts(&entry.name, entry.mime.as_deref())))
            {
                return None;
            }
            entry.modified = metadata.modified().ok();
            Some(entry.with_link(link.is_symlink(), link.is_symlink() && target.is_none()))
        })
        .collect();
    model.set_classified_entries(entries);
    model.visible_len();
    Ok(Listing {
        sensitive: !recent && places::is_sensitive(&folder, &home()),
        writable: !saving || can_write(&folder),
        folder,
        model,
        locked,
    })
}

// Wide enough to list every column beside the preview within the app chrome.
fn default_chooser_size() -> iced::Size {
    iced::Size::new(1020.0, 640.0)
}

fn chooser_size(width: f32, height: f32) -> Option<iced::Size> {
    (width.is_finite()
        && height.is_finite()
        && (420.0..=3840.0).contains(&width)
        && (320.0..=2160.0).contains(&height))
    .then(|| iced::Size::new(width, height))
}

fn dedupe_suggested_extension<'a>(name: &'a str, suggested: Option<&str>) -> &'a str {
    let Some(suggested) = suggested else {
        return name;
    };
    let stem_end = name_stem_end(suggested);
    let Some(ext) = suggested.get(stem_end..).filter(|e| e.len() >= 2 && e.starts_with('.'))
    else {
        return name;
    };
    let Some(without_last) = name.len().checked_sub(ext.len()).and_then(|i| {
        name.get(i..)
            .filter(|tail| tail.eq_ignore_ascii_case(ext))
            .and_then(|_| name.get(..i))
    }) else {
        return name;
    };
    if without_last.len() > ext.len()
        && without_last
            .len()
            .checked_sub(ext.len())
            .and_then(|i| without_last.get(i..))
            .is_some_and(|tail| tail.eq_ignore_ascii_case(ext))
    {
        without_last
    } else {
        name
    }
}

fn save_name(name: &str, filter: Option<&desktop_portal::Filter>, replace: bool) -> String {
    use desktop_portal::Pattern;
    let Some(filter) = filter else {
        return name.into();
    };
    let mime = FileTypeTable::host().classify(name).mime;
    if filter.accepts(name, Some(&mime))
        && (Path::new(name).extension().is_some()
            || filter
                .patterns
                .iter()
                .any(|pattern| matches!(pattern, Pattern::Glob(glob) if glob == "*")))
    {
        return name.into();
    }
    let suffix = filter.patterns.iter().find_map(|pattern| match pattern {
        Pattern::Glob(glob) => glob.strip_prefix("*.").filter(|s| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        }),
        Pattern::Mime(mime) => match mime.as_str() {
            "text/plain" => Some("txt"),
            "application/pdf" => Some("pdf"),
            "image/png" => Some("png"),
            "image/jpeg" => Some("jpg"),
            _ => None,
        },
    });
    let Some(suffix) = suffix else {
        return name.into();
    };
    let path = Path::new(name);
    let stem = if replace {
        path.file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or(name)
    } else if path.extension().is_some() {
        return name.into();
    } else {
        name
    };
    format!("{stem}.{suffix}")
}

impl App {
    fn new() -> (Self, Task<Message>) {
        let (themes, boot) = system_dialog::themes();
        let folder_state = last_folder_path();
        let size_state = atomic_state::xdg_state_path("enzimos", "chooser-size")
            .ok()
            .flatten();
        let chooser_size = size_state
            .as_deref()
            .and_then(|path| {
                serde_json::from_str::<(f32, f32)>(
                    atomic_state::load(path, "chooser-size", 1).body(),
                )
                .ok()
            })
            .and_then(|(width, height)| chooser_size(width, height))
            .unwrap_or_else(default_chooser_size);
        (
            Self {
                dialogs: HashMap::new(),
                consents: HashMap::new(),
                waiting_access: VecDeque::new(),
                scans: HashMap::new(),
                prints: HashMap::new(),
                print_parent_protocol: None,
                prompts: HashMap::new(),
                measurer: std::cell::OnceCell::new(),
                closed: Default::default(),
                themes,
                last_folder: folder_state.as_ref().and_then(|path| {
                    let state = atomic_state::load(path, "chooser-folder", 1);
                    use std::os::unix::ffi::OsStringExt;
                    let bytes: Vec<u8> = serde_json::from_str(state.body()).ok()?;
                    let folder = PathBuf::from(std::ffi::OsString::from_vec(bytes));
                    folder.is_absolute().then_some(folder)
                }),
                folder_state,
                size_state,
                chooser_size,
                drives: None,
                drives_loading: false,
            },
            boot.map(|event| Message::Theme(Box::new(event))),
        )
    }
    fn tokens(&self) -> &EnzTheme {
        self.themes.theme()
    }
    fn finish(&mut self, window: window::Id, outcome: Outcome) -> Task<Message> {
        let mut saves = Vec::new();
        if let Some(mut dialog) = self.dialogs.remove(&window) {
            self.chooser_size = dialog.size;
            if let (Some(path), Ok(body)) = (
                self.size_state.clone(),
                serde_json::to_string(&(dialog.size.width, dialog.size.height)),
            ) {
                saves.push((path, "chooser-size", body));
            }
            if let Outcome::Chosen { paths, .. } = &outcome
                && let Some(folder) = paths.first().and_then(|p| {
                    if dialog.request.directory {
                        Some(p.as_path())
                    } else {
                        p.parent()
                    }
                })
            {
                self.last_folder = Some(folder.to_path_buf());
                use std::os::unix::ffi::OsStrExt;
                if let (Some(path), Ok(body)) = (
                    self.folder_state.clone(),
                    serde_json::to_string(folder.as_os_str().as_bytes()),
                ) {
                    saves.push((path, "chooser-folder", body));
                }
            }
            dialog.answer(outcome);
        }
        // Dropping an unanswered consent reply signals dismissal without an explicit decision.
        let next = if self.consents.remove(&window).is_some() && self.consents.is_empty() {
            self.show_waiting_access()
        } else {
            Task::none()
        };
        self.scans.remove(&window);
        self.prints.remove(&window);
        self.prompts.remove(&window);
        let save = Task::future(async {
            let _ = tokio::task::spawn_blocking(move || {
                for (path, name, body) in saves {
                    let _ = atomic_state::save_atomic(&path, name, 1, &body);
                }
            })
            .await;
        })
        .discard();
        Task::batch([window::close(window), next, save])
    }

    /// Shows the oldest waiting access request that is still wanted.
    fn show_waiting_access(&mut self) -> Task<Message> {
        while let Some((request, reply)) = self.waiting_access.pop_front() {
            if !self.closed.remove(&request.id) {
                return self.show_access(request, reply);
            }
        }
        Task::none()
    }

    fn show_access(
        &mut self,
        request: AccessRequest,
        reply: oneshot::Sender<AccessAnswer>,
    ) -> Task<Message> {
        i18n::initialize();
        let parent = request.parent.clone();
        let modal = request.modal;
        let consent = Consent {
            request,
            parent: None,
            reply: Some(reply),
            gate: ArmGate::default(),
        };
        let height = self.measurer().map_or(280.0, |measurer| {
            let (content, footer) = self.consent_parts(window::Id::unique(), &consent);
            let padding = iced::Padding::new(CONSENT_PADDING);
            measurer.dialog_height(content, footer, 460.0, padding, CONSENT_SPACING, 0.0)
        });
        let (window, open) = window::open(window::Settings {
            size: iced::Size::new(460.0, height),
            resizable: false,
            decorations: false,
            exit_on_close_request: false,
            platform_specific: window::settings::PlatformSpecific {
                application_id: "dev.enzim.PortalAccess".into(),
                ..Default::default()
            },
            ..Default::default()
        });
        self.consents.insert(window, consent);
        open.then(move |window| {
            parent::connect(window, parent.clone(), modal)
                .map(move |lease| Message::ConsentParent(window, lease))
                .chain(Task::done(Message::Shown(window)))
        })
    }
    fn finish_prompt(&mut self, window: window::Id, answer: PortalDialogAnswer) -> Task<Message> {
        if let Some(prompt) = self.prompts.remove(&window) {
            prompt.send(answer);
        }
        window::close(window)
    }
    fn measurer(&self) -> Option<&Measurer> {
        self.measurer.get_or_init(Measurer::new).as_ref()
    }

    fn window_title(&self, window: window::Id) -> String {
        if self.scans.contains_key(&window) {
            return tr("shell-scan-title").into();
        }
        if let Some(dialog) = self.prints.get(&window) {
            return dialog.title().to_owned();
        }
        if let Some(prompt) = self.prompts.get(&window) {
            return prompt.title();
        }
        match (self.dialogs.get(&window), self.consents.get(&window)) {
            (Some(dialog), _) => dialog.title(),
            (None, Some(consent)) => consent.request.title.text(),
            _ => tr("shell-files").to_owned(),
        }
    }

    fn armed(&self, window: window::Id) -> bool {
        self.dialogs
            .get(&window)
            .map(|d| d.gate)
            .or_else(|| self.consents.get(&window).map(|c| c.gate))
            .or_else(|| self.scans.get(&window).map(|p| p.gate))
            .or_else(|| self.prints.get(&window).map(|p| p.gate))
            .or_else(|| self.prompts.get(&window).map(|p| p.gate))
            .is_some_and(|gate| gate.armed())
    }
    fn gate_mut(&mut self, window: window::Id) -> Option<&mut ArmGate> {
        match self.dialogs.get_mut(&window) {
            Some(dialog) => Some(&mut dialog.gate),
            None => self
                .consents
                .get_mut(&window)
                .map(|c| &mut c.gate)
                .or_else(|| self.scans.get_mut(&window).map(|p| &mut p.gate))
                .or_else(|| self.prints.get_mut(&window).map(|p| &mut p.gate))
                .or_else(|| self.prompts.get_mut(&window).map(|p| &mut p.gate)),
        }
    }
    fn update(&mut self, message: Message) -> Task<Message> {
        if let Some(window) = acting_window(&message)
            && !self.armed(window)
        {
            return Task::none();
        }
        match message {
            Message::Shown(window) => {
                if let Some(gate) = self.gate_mut(window) {
                    gate.shown(std::time::Instant::now());
                    let wake = ArmGate::wake(Message::Armed);
                    if let Some(dialog) = self.dialogs.get(&window) {
                        let desired = self.chooser_size;
                        let resize = window::monitor_size(window).then(move |monitor| {
                            let size = monitor.map_or(desired, |screen| {
                                iced::Size::new(
                                    desired.width.min((screen.width - 48.0).max(420.0)),
                                    desired.height.min((screen.height - 96.0).max(320.0)),
                                )
                            });
                            window::resize(window, size)
                        });
                        let focus = if dialog.request.kind == Kind::Save {
                            focus_name(window, &dialog.name)
                        } else {
                            Task::none()
                        };
                        return Task::batch([wake, focus, resize]);
                    }
                    if let Some(dialog) = self.prints.get(&window) {
                        return Task::batch([wake, dialog.parent_task(window)]);
                    }
                    return wake;
                }
            }
            Message::Focused(window) => {
                if let Some(gate) = self.gate_mut(window)
                    && gate.focused(std::time::Instant::now())
                {
                    return ArmGate::wake(Message::Armed);
                }
            }
            Message::Armed => {}
            // The title bar offers only Close; dialogs other than the chooser keep their size.
            Message::Window(window, WindowCommand::Close) => return self.update(Message::Cancel(window)),
            Message::Window(_, WindowCommand::Minimize) => {}
            Message::Window(window, WindowCommand::ToggleMaximize | WindowCommand::Resize(_))
                if !self.dialogs.contains_key(&window) => {}
            Message::Window(window, command) => return command.into_task(window),
            Message::Sidebar(window, state) => {
                if let Some(dialog) = self.dialogs.get_mut(&window) {
                    dialog.nav = state;
                }
            }
            Message::Theme(event) => {
                return self
                    .themes
                    .update(*event)
                    .map(|event| Message::Theme(Box::new(event)));
            }
            Message::DriveTick if !self.dialogs.is_empty() && !self.drives_loading => {
                self.drives_loading = true;
                return Task::perform(drives::mounted(), Message::DriveList);
            }
            Message::DriveTick => {}
            Message::DriveList(drives) => {
                self.drives_loading = false;
                if self.drives != drives {
                    self.drives = drives;
                }
            }
            Message::DriveAction(window, id, eject) => {
                let drive = self
                    .drives
                    .as_ref()
                    .and_then(|drives| drives.iter().find(|drive| drive.path == id))
                    .cloned();
                if let Some(drive) = drive {
                    let ejected = drive.mount.clone().filter(|_| eject);
                    return Task::perform(
                        async move {
                            if eject {
                                drives::eject_mounted_udisks(&drive).await.map(|()| None)
                            } else if let Some(mount) = drive.mount {
                                Ok(Some(mount))
                            } else {
                                drives::mount_drive(&drive).await.map(Some)
                            }
                        },
                        move |result| Message::DriveDone(window, ejected, result),
                    );
                }
            }
            Message::DriveDone(window, ejected, result) => {
                let Some(dialog) = self.dialogs.get_mut(&window) else {
                    return Task::none();
                };
                let nav = match result {
                    Ok(Some(path)) => dialog.go(window, path),
                    Ok(None) if ejected.is_some_and(|mount| dialog.folder.starts_with(mount)) => {
                        dialog.go(window, home())
                    }
                    Ok(None) => Task::none(),
                    Err(problem) => {
                        dialog.notice = Some(problem);
                        Task::none()
                    }
                };
                return Task::batch([nav, Task::done(Message::DriveTick)]);
            }
            Message::Context(window, path, at) => {
                if let Some(dialog) = self.dialogs.get_mut(&window) {
                    dialog.open_menu(path, at);
                }
            }
            Message::Menu(window, event) => {
                let Some(dialog) = self.dialogs.get_mut(&window) else {
                    return Task::none();
                };
                let Some(mut menu) = dialog.menu.take() else {
                    return Task::none();
                };
                let action = apply_event(&mut menu.model, &mut menu.state, &event);
                let path = menu.path.clone();
                if menu.state.is_open() {
                    dialog.menu = Some(menu);
                }
                match action.as_ref().map(enzui_core::menu_model::EntryId::as_str) {
                    Some("open") => return self.update(Message::Activate(window, path)),
                    Some("new") => {
                        return self.update(Message::NewFolder(window, Some(String::new())));
                    }
                    Some("hidden") => return self.update(Message::Hidden(window)),
                    Some("copy") => {
                        return iced::clipboard::write(path.to_string_lossy().into_owned())
                            .map(move |result| Message::CopyDone(window, result.is_ok()));
                    }
                    Some("rename") => {
                        let name = path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        dialog.renaming = Some((path, name));
                        dialog.new_folder = None;
                        return focus(window, iced::widget::Id::new(RENAME));
                    }
                    _ => {}
                }
            }
            Message::CopyDone(window, false) => {
                if let Some(dialog) = self.dialogs.get_mut(&window) {
                    dialog.notice = Some(tr("shell-chooser-copy-failed").into());
                }
            }
            Message::CopyDone(_, true) => {}
            Message::RenameDraft(window, draft) => {
                if let Some((_, name)) = self
                    .dialogs
                    .get_mut(&window)
                    .and_then(|d| d.renaming.as_mut())
                {
                    *name = draft;
                }
            }
            Message::Rename(window) => {
                let Some(dialog) = self.dialogs.get_mut(&window) else {
                    return Task::none();
                };
                let Some((path, name)) = &dialog.renaming else {
                    return Task::none();
                };
                let Some(parent) = path.parent() else {
                    return Task::none();
                };
                if let Some(problem) = dialog.folder_name_problem(name) {
                    dialog.notice = Some(problem.into());
                    return Task::none();
                }
                if dialog.changing.is_some() {
                    return Task::none();
                }
                let (path, target) = (path.clone(), parent.join(name.trim()));
                let task = off_thread(
                    parent.to_path_buf(),
                    move || {
                        use rustix::fs::{CWD, RenameFlags, renameat_with};
                        renameat_with(CWD, &path, CWD, &target, RenameFlags::NOREPLACE)
                            .map(|()| None)
                            .map_err(|error| match error {
                                rustix::io::Errno::EXIST => {
                                    tr("shell-something-with-this-name-is-already-here").into()
                                }
                                error => tr!(
                                    "shell-chooser-rename-failed", "error" => error.to_string()
                                ),
                            })
                    },
                    move |result| Message::Changed(window, result),
                );
                return held(&mut dialog.changing, task);
            }
            Message::Changed(window, result) => {
                if let Some(dialog) = self.dialogs.get_mut(&window) {
                    dialog.changing = None;
                    match result {
                        Ok(Some(folder)) => return dialog.go(window, folder),
                        Ok(None) => return dialog.load(window),
                        Err(problem) => dialog.notice = Some(problem),
                    }
                }
            }
            Message::Places(window, places) => {
                if let Some(dialog) = self.dialogs.get_mut(&window) {
                    match places {
                        Places::Standard(places) => dialog.standard = places,
                        Places::Pinned(places) => dialog.pinned = places,
                        Places::Devices(places) => dialog.devices = places,
                        Places::Clock24h(on) => dialog.clock_24h = on,
                    }
                }
            }
            Message::Typed(window, id, typed) => {
                if let Some(dialog) = self.dialogs.get_mut(&window)
                    && dialog.question_id == id
                {
                    let (load, accept) = dialog.open_typed(window, typed);
                    return if accept {
                        Task::batch([load, self.update(Message::Accept(window))])
                    } else {
                        load
                    };
                }
            }
            Message::Listed(window, id, result) => {
                if let Some(dialog) = self.dialogs.get_mut(&window) {
                    dialog.apply_listing(id, &result);
                }
            }
            Message::Resized(window, size) => {
                if let Some(dialog) = self.dialogs.get_mut(&window)
                    && let Some(size) = chooser_size(size.width, size.height)
                {
                    dialog.size = size;
                }
            }
            Message::ReplaceFocus(window, event) => {
                return event
                    .focus_operation(true)
                    .map_or_else(Task::none, |operation| operate(window, operation));
            }
            Message::DismissReplace(window) => {
                if let Some(dialog) = self.dialogs.get_mut(&window) {
                    dialog.replacing.clear();
                    if dialog.request.kind == Kind::Save {
                        return focus(window, iced::widget::Id::new(NAME));
                    }
                }
            }
            Message::SearchSubmit(window) => {
                if let Some(path) = self.dialogs.get(&window).and_then(|d| d.cursor.clone()) {
                    return self.update(Message::Activate(window, path));
                }
            }
            Message::FileChoice(window, index, value) => {
                if let Some(choice) = self
                    .dialogs
                    .get_mut(&window)
                    .and_then(|dialog| dialog.request.choices.get_mut(index))
                    && (choice.options.iter().any(|(id, _)| id == &value)
                        || choice.options.is_empty() && matches!(value.as_str(), "true" | "false"))
                {
                    choice.value = value;
                }
            }
            Message::ChooserParent(window, lease) => {
                if let Some(dialog) = self.dialogs.get_mut(&window) {
                    dialog.parent = lease;
                }
            }
            Message::ConsentParent(window, lease) => {
                if let Some(dialog) = self.consents.get_mut(&window) {
                    dialog.parent = lease;
                }
            }
            Message::Portal(Incoming(event)) => {
                match event.lock().ok().and_then(|mut e| e.take()) {
                    Some(Event::Appearance { .. }) => {
                        i18n::initialize();
                        system_dialog::follow_appearance(&mut self.themes);
                    }
                    Some(Event::Begin(request, reply)) => {
                        i18n::initialize();
                        if self.closed.remove(&request.id) {
                            let _ = reply.send(Outcome::Cancelled);
                            return Task::none();
                        }
                        let (window, open) = window::open(window::Settings {
                            size: self.chooser_size,
                            position: window::Position::Centered,
                            min_size: Some(iced::Size::new(420.0, 320.0)),
                            ..chrome_settings("dev.enzim.FileChooser", ShellLayout::TitlebarSidebarContent)
                        });
                        let parent = request.parent.clone();
                        let modal = request.modal;
                        let mut dialog = Dialog::new(request, reply, self.last_folder.as_deref());
                        dialog.size = self.chooser_size;
                        let load = dialog.load(window);
                        let places = held(&mut dialog.places, read_places(window));
                        self.dialogs.insert(window, dialog);
                        return Task::batch([
                            load,
                            places,
                            Task::done(Message::DriveTick),
                            open.then(move |window| {
                                parent::connect(window, parent.clone(), modal)
                                    .map(move |lease| Message::ChooserParent(window, lease))
                                    .chain(Task::done(Message::Shown(window)))
                            }),
                        ]);
                    }
                    Some(Event::Access(request, reply)) => {
                        if self.closed.remove(&request.id) {
                            drop(reply);
                            return Task::none();
                        }
                        if !self.consents.is_empty() {
                            self.waiting_access.push_back((request, reply));
                            return Task::none();
                        }
                        return self.show_access(request, reply);
                    }
                    Some(Event::Scan(preferred, reply, lifetime)) => {
                        i18n::initialize();
                        if !self.scans.is_empty() {
                            return Task::none();
                        }
                        let (window, open) = window::open(window::Settings {
                            size: iced::Size::new(820.0, 672.0),
                            min_size: Some(iced::Size::new(720.0, 500.0)),
                            ..chrome_settings("dev.enzim.PortalDialog", ShellLayout::TitlebarContent)
                        });
                        let mut dialog = scan::Dialog::new(preferred, reply);
                        dialog._lifetime = lifetime;
                        let find = dialog.update(window, scan::Action::Search);
                        self.scans.insert(window, dialog);
                        return Task::batch([open.map(Message::Shown), find]);
                    }
                    Some(Event::Print(request, reply)) => {
                        i18n::initialize();
                        if self.closed.remove(&request.id) {
                            return Task::none();
                        }
                        let width = if request.selection.is_some() {
                            480.0
                        } else {
                            460.0
                        };
                        let measure_options = request.preparing
                            || request
                                .printers
                                .as_ref()
                                .is_ok_and(|queues| queues.len() > 1);
                        let mut dialog = portal_print::Dialog::new(request, reply);
                        dialog.measuring = measure_options;
                        let height = self.measurer().map_or(476.0, |measurer| {
                            let (content, footer) = dialog.parts(window::Id::unique(), self.tokens());
                            measurer.dialog_height(content, footer, width, BODY_PADDING, PRINT_SPACING, titlebar_height())
                        });
                        dialog.measuring = false;
                        let (window, open) = window::open(window::Settings {
                            size: iced::Size::new(width, height),
                            min_size: Some(iced::Size::new(360.0, 120.0)),
                            ..chrome_settings("dev.enzim.PortalPrint", ShellLayout::TitlebarContent)
                        });
                        self.prints.insert(window, dialog);
                        return open.map(Message::Shown);
                    }
                    Some(Event::Dialog(request, reply)) => {
                        i18n::initialize();
                        if self.closed.remove(&request.id) {
                            return Task::none();
                        }
                        let prompt = prompt::Prompt::new(request, reply);
                        let height = match &prompt.request.kind {
                            PortalDialogKind::SetWallpaper { .. } => 460.0,
                            _ => self.measurer().map_or(340.0, |measurer| {
                                let (content, footer) = prompt.parts(window::Id::unique(), self.tokens().clone());
                                measurer.dialog_height(content, footer, 480.0, BODY_PADDING, PROMPT_SPACING, titlebar_height())
                            }),
                        };
                        let request = &prompt.request;
                        let parent = request.parent.clone();
                        let modal = request.modal;
                        let settings = window::Settings {
                            size: iced::Size::new(480.0, height),
                            resizable: false,
                            minimizable: false,
                            ..chrome_settings("dev.enzim.PortalDialog", ShellLayout::TitlebarContent)
                        };
                        let (window, open) = match &request.activation_token {
                            Some(token) => window::open_with_activation(
                                settings,
                                window::ActivationToken::from_raw(token.clone()),
                            ),
                            None => window::open(settings),
                        };
                        self.prompts.insert(window, prompt);
                        return open.then(move |window| {
                            Task::batch([
                                Task::done(Message::Shown(window)),
                                parent::connect(window, parent.clone(), modal)
                                    .map(move |lease| Message::PromptParent(window, lease)),
                            ])
                        });
                    }
                    Some(Event::AppChoicesChanged(id, choices)) => {
                        if let Some(prompt) = self.prompts.values_mut().find(|p| p.request.id == id)
                        {
                            prompt.replace_choices(choices);
                        }
                    }
                    Some(Event::Close(id)) => {
                        let window = self
                            .dialogs
                            .iter()
                            .find(|(_, d)| d.request.id == id)
                            .map(|(w, _)| *w)
                            .or_else(|| {
                                self.consents
                                    .iter()
                                    .find(|(_, c)| c.request.id == id)
                                    .map(|(w, _)| *w)
                            })
                            .or_else(|| {
                                self.prints
                                    .iter()
                                    .find(|(_, p)| p.id() == id)
                                    .map(|(w, _)| *w)
                            })
                            .or_else(|| {
                                self.prompts
                                    .iter()
                                    .find(|(_, p)| p.request.id == id)
                                    .map(|(w, _)| *w)
                            });
                        match window {
                            Some(window) => return self.finish(window, Outcome::Cancelled),
                            // Dropping a waiting reply dismisses it without a decision.
                            None if self.waiting_access.iter().any(|(r, _)| r.id == id) => {
                                self.waiting_access.retain(|(r, _)| r.id != id);
                            }
                            // The request may still be on its way to this window.
                            None if self.closed.len() < 256 => {
                                self.closed.insert(id);
                            }
                            None => {}
                        }
                    }
                    None => {}
                }
            }
            Message::Scan(window, action) => {
                if let Some(dialog) = self.scans.get_mut(&window) {
                    return dialog.update(window, action);
                }
            }
            Message::PrintAccept(window) => {
                if self
                    .prints
                    .get(&window)
                    .is_some_and(portal_print::Dialog::can_finish)
                    && let Some(dialog) = self.prints.remove(&window)
                {
                    dialog.answer();
                    return window::close(window);
                }
            }
            Message::PrintEdit(window, edit) => {
                if let Some(dialog) = self.prints.get_mut(&window) {
                    dialog.edit(edit);
                }
            }
            Message::PrintSurface(window, surface) => {
                if let Some(dialog) = self.prints.get_mut(&window) {
                    dialog.attach(&mut self.print_parent_protocol, surface);
                }
            }
            Message::PromptParent(window, lease) => {
                if let Some(prompt) = self.prompts.get_mut(&window) {
                    prompt.parent = lease;
                }
            }
            Message::Prompt(window, prompt::Action::Accept) => {
                let Some(prompt) = self.prompts.get_mut(&window) else {
                    return Task::none();
                };
                if !prompt.awaiting_token
                    && let Some(answer) = prompt.answer(None)
                {
                    if let PortalDialogAnswer::Application { id, .. } = answer {
                        prompt.awaiting_token = true;
                        return window::request_activation_token(window).map(move |token| {
                            Message::PromptToken(
                                window,
                                id.clone(),
                                token.ok().map(window::ActivationToken::into_raw),
                            )
                        });
                    }
                    return self.finish_prompt(window, answer);
                }
            }
            Message::PromptToken(window, id, token) => {
                if let Some(prompt) = self.prompts.get_mut(&window) {
                    prompt.awaiting_token = false;
                    if matches!(
                        prompt.answer(None),
                        Some(PortalDialogAnswer::Application { id: selected, .. }) if selected == id
                    ) {
                        return self.finish_prompt(
                            window,
                            PortalDialogAnswer::Application {
                                id,
                                activation_token: token,
                            },
                        );
                    }
                }
            }
            Message::Prompt(window, action) => {
                if let Some(prompt) = self.prompts.get_mut(&window)
                    && !prompt.awaiting_token
                {
                    let (accept, task) = prompt.edit(action);
                    if accept {
                        return self.update(Message::Prompt(window, prompt::Action::Accept));
                    }
                    return task;
                }
            }
            Message::Grant(window, grant) => {
                if let Some(consent) = self.consents.get_mut(&window)
                    && let Some(reply) = consent.reply.take()
                {
                    let _ = reply.send(consent.answer(grant));
                }
                return self.finish(window, Outcome::Cancelled);
            }
            Message::Choice(window, index, checked) => {
                if let Some(choice) = self
                    .consents
                    .get_mut(&window)
                    .and_then(|c| c.request.choices.get_mut(index))
                {
                    choice.checked = checked;
                }
            }
            Message::Cancel(window)
                if self
                    .dialogs
                    .get(&window)
                    .is_some_and(|d| !d.replacing.is_empty()) =>
            {
                if let Some(dialog) = self.dialogs.get_mut(&window) {
                    dialog.replacing.clear();
                }
            }
            Message::Closed(window) | Message::Cancel(window) => {
                return self.finish(window, Outcome::Cancelled);
            }
            Message::Key(window, key, modifiers) if self.dialogs.contains_key(&window) => {
                use iced::keyboard::{Key, key::Named};
                let Some(dialog) = self.dialogs.get_mut(&window) else {
                    return Task::none();
                };
                match key.as_ref() {
                    Key::Named(Named::Escape) if dialog.editing.is_some() => {
                        return self.update(Message::PathEdit(window, BreadcrumbEditEvent::Cancel));
                    }
                    Key::Named(Named::Escape) if dialog.renaming.is_some() => {
                        dialog.renaming = None;
                    }
                    Key::Named(Named::Escape) if dialog.new_folder.is_some() => {
                        return self.update(Message::NewFolder(window, None));
                    }
                    Key::Named(Named::Escape) if !dialog.replacing.is_empty() => {
                        return self.update(Message::DismissReplace(window));
                    }
                    Key::Named(Named::Escape) if !dialog.query.is_empty() => {
                        return self.update(Message::Query(window, String::new()));
                    }
                    Key::Named(Named::Escape) => return self.update(Message::Cancel(window)),
                    Key::Named(Named::Enter)
                        if !dialog.replacing.is_empty() && modifiers.is_empty() =>
                    {
                        return self.update(Message::Replace(window));
                    }
                    Key::Named(Named::Enter)
                        if dialog.editing.is_some() && modifiers.is_empty() =>
                    {
                        return self.update(Message::PathEdit(window, BreadcrumbEditEvent::Commit));
                    }
                    Key::Named(Named::Backspace)
                        if dialog.editing.is_some() && modifiers.is_empty() =>
                    {
                        let mut path = dialog.editing.clone().unwrap_or_default();
                        path.pop();
                        return self.update(Message::PathEdit(
                            window,
                            BreadcrumbEditEvent::Changed(path),
                        ));
                    }
                    Key::Named(Named::Backspace)
                        if !dialog.query.is_empty() && modifiers.is_empty() =>
                    {
                        let mut query = dialog.query.clone();
                        query.pop();
                        return self.update(Message::Query(window, query));
                    }
                    Key::Named(Named::Tab)
                        if modifiers.is_empty()
                            || modifiers == iced::keyboard::Modifiers::SHIFT =>
                    {
                        return if modifiers.shift() {
                            operate(
                                window,
                                iced::advanced::widget::operation::focusable::focus_previous(),
                            )
                        } else {
                            operate(
                                window,
                                iced::advanced::widget::operation::focusable::focus_next(),
                            )
                        };
                    }
                    Key::Named(Named::F5) if modifiers.is_empty() => {
                        return self.update(Message::Refresh(window));
                    }
                    Key::Character("h" | "H") if modifiers.command() => {
                        return self.update(Message::Hidden(window));
                    }
                    Key::Character("a" | "A") if modifiers.command() && dialog.request.multiple => {
                        dialog.select_all();
                    }

                    Key::Named(Named::Backspace | Named::ArrowUp) if modifiers.alt() => {
                        return self.update(Message::Up(window));
                    }
                    Key::Named(Named::Backspace) if modifiers.is_empty() => {
                        return self.update(Message::Up(window));
                    }
                    Key::Named(Named::Enter) if modifiers.is_empty() => {
                        if let Some(path) = dialog.cursor.clone() {
                            return self.update(Message::Activate(window, path));
                        }
                    }
                    Key::Named(Named::Space) if modifiers.is_empty() && dialog.request.multiple => {
                        if let Some(path) = dialog.cursor.clone() {
                            return self.update(Message::Select(window, path));
                        }
                    }
                    Key::Named(
                        key @ (Named::ArrowDown
                        | Named::ArrowUp
                        | Named::ArrowLeft
                        | Named::ArrowRight
                        | Named::Home
                        | Named::End),
                    ) if modifiers.is_empty() => {
                        if let Some(y) = dialog.move_cursor(key) {
                            return Task::batch([
                                scroll_to(window, y),
                                operate(
                                    window,
                                    iced::advanced::widget::operation::focusable::unfocus(),
                                ),
                            ]);
                        }
                    }
                    Key::Character("l") if modifiers.command() => {
                        return self.update(Message::PathEdit(window, BreadcrumbEditEvent::Begin));
                    }
                    Key::Character("f") if modifiers.command() => {
                        return focus(window, iced::widget::Id::new(SEARCH));
                    }
                    Key::Character("n" | "N") if modifiers.command() && modifiers.shift() => {
                        return self.update(Message::NewFolder(window, Some(String::new())));
                    }
                    Key::Character(text)
                        if !modifiers.command()
                            && !modifiers.alt()
                            && !modifiers.logo()
                            && !text.chars().any(char::is_control) =>
                    {
                        if let Some(draft) = &dialog.editing {
                            let draft = draft.clone() + text;
                            return self.update(Message::PathEdit(
                                window,
                                BreadcrumbEditEvent::Changed(draft),
                            ));
                        }
                        let query = dialog.query.clone() + text;
                        return self.update(Message::Query(window, query));
                    }
                    _ => {}
                }
            }
            Message::Key(
                window,
                iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                _,
            ) => return self.finish(window, Outcome::Cancelled),
            Message::PromptEscape(window)
                if self.prompts.contains_key(&window) || self.prints.contains_key(&window) =>
            {
                return self.finish(window, Outcome::Cancelled);
            }
            // Enter confirms only the app choice; prompts that share data or
            // devices need the button.
            Message::Key(window, iced::keyboard::Key::Named(iced::keyboard::key::Named::Enter), modifiers)
                if modifiers.is_empty()
                    && self.prompts.get(&window).is_some_and(|prompt| {
                        matches!(prompt.request.kind, PortalDialogKind::OpenWith { .. })
                    }) =>
            {
                return self.update(Message::Prompt(window, prompt::Action::Accept));
            }
            Message::Key(..) | Message::PromptEscape(_) => {}
            Message::Accept(window) => {
                if let Some(dialog) = self.dialogs.get_mut(&window)
                    && dialog.replacing.is_empty()
                {
                    return dialog.check(window, Vec::new());
                }
            }
            Message::Replace(window) => {
                if let Some(dialog) = self.dialogs.get_mut(&window)
                    && !dialog.replacing.is_empty()
                {
                    let confirmed = dialog.replacing.clone();
                    return dialog.check(window, confirmed);
                }
            }
            Message::Checked(window, id, confirmed, result) => {
                let Some(dialog) = self.dialogs.get_mut(&window) else {
                    return Task::none();
                };
                if dialog.question_id != id || dialog.replacing != confirmed {
                    return Task::none();
                }
                match result {
                    Err(notice) => {
                        dialog.replacing.clear();
                        dialog.notice = Some(notice);
                    }
                    Ok(Check::Folder(folder)) => {
                        dialog.name.clear();
                        dialog.replacing.clear();
                        return dialog.go(window, folder);
                    }
                    Ok(Check::Ready { existing, .. })
                        if !existing.is_empty() && existing != confirmed =>
                    {
                        dialog.replacing = existing;
                        return focus(
                            window,
                            enzui_core::identity::derive_id("chooser-replace", "confirm"),
                        );
                    }
                    Ok(Check::Ready { paths, existing }) => {
                        let outcome = dialog.outcome(paths, !existing.is_empty());
                        return self.finish(window, outcome);
                    }
                }
            }
            other => {
                let window = match &other {
                    Message::Go(w, _)
                    | Message::Up(w)
                    | Message::Activate(w, _)
                    | Message::Select(w, _)
                    | Message::Click(w, ..)
                    | Message::Sort(w, _)
                    | Message::Name(w, _)
                    | Message::Filter(w, _)
                    | Message::Hidden(w)
                    | Message::Refresh(w)
                    | Message::Query(w, _)
                    | Message::PathEdit(w, _)
                    | Message::Crumb(w, _)
                    | Message::NewFolder(w, _)
                    | Message::CreateFolder(w)
                    | Message::Recent(w)
                    | Message::Grid(w) => *w,
                    _ => return Task::none(),
                };
                let Some(dialog) = self.dialogs.get_mut(&window) else {
                    return Task::none();
                };
                dialog.drop_question();
                match other {
                    Message::Go(_, folder) => {
                        return dialog.go(window, folder);
                    }
                    Message::Up(_) => {
                        if let Some(parent) = dialog.folder.parent().map(Path::to_path_buf) {
                            return dialog.go(window, parent);
                        }
                    }
                    Message::Activate(_, path) if dialog.is_folder(&path) => {
                        return dialog.go(window, path);
                    }
                    Message::Activate(_, path) => {
                        if !dialog.selected.contains(&path) {
                            dialog.select(path, false);
                        }
                        return self.update(Message::Accept(window));
                    }
                    Message::Click(_, path, point, modifiers) => {
                        if point.is_none_or(|point| {
                            modifiers.is_empty() && dialog.double_click(&path, point)
                        }) {
                            return self.update(Message::Activate(window, path));
                        }
                        if !modifiers.is_empty() {
                            dialog.last_click = None;
                        }
                        dialog.select_click(path, modifiers);
                    }
                    Message::Select(_, path) => {
                        dialog.last_click = None;
                        dialog.select(path, true);
                    }
                    Message::Sort(_, key) => {
                        dialog.model.toggle_sort(key);
                        dialog.last_click = None;
                        return scroll_to(window, 0.0);
                    }
                    Message::Name(_, name) => {
                        dialog.name = name.chars().filter(|c| *c != '/').take(255).collect();
                        dialog.replacing.clear();
                        dialog.notice = None;
                    }
                    Message::Filter(_, filter) => {
                        if dialog.filter == filter {
                            return Task::none();
                        }
                        dialog.filter = filter;
                        if dialog.request.kind == Kind::Save && !dialog.name.trim().is_empty() {
                            dialog.name = save_name(dialog.name.trim(), dialog.save_filter(), true);
                        }
                        return Task::batch([dialog.load(window), scroll_to(window, 0.0)]);
                    }
                    Message::Refresh(_) => return dialog.load(window),
                    Message::Hidden(_) => {
                        let show = !dialog.model.show_hidden();
                        dialog.model.set_show_hidden(show);
                        dialog.retain_visible_selection();
                        return scroll_to(window, 0.0);
                    }
                    Message::Query(_, query) => {
                        dialog.query = query.chars().take(200).collect();
                        dialog.model.set_query(dialog.query.clone());
                        dialog.selected.clear();
                        dialog.cursor = None;
                        dialog.anchor = None;
                        dialog.last_click = None;
                        dialog.select_search_match();
                        return scroll_to(window, 0.0);
                    }
                    Message::Crumb(_, index) => {
                        let (_, paths) = places::trail(&dialog.folder, &home());
                        if let Some(path) = paths.get(index).cloned() {
                            return dialog.go(window, path);
                        }
                    }
                    Message::PathEdit(_, event) => {
                        let focus = edit_focus_operation::<()>(
                            &event,
                            iced::advanced::widget::Id::new(PATH_BAR),
                        )
                        .map_or_else(Task::none, |operation| operate(window, operation));
                        match event {
                            BreadcrumbEditEvent::Begin => {
                                let folder = dialog.folder.display().to_string();
                                dialog.editing = Some(if dialog.recent {
                                    "~/".into()
                                } else if folder.ends_with('/') {
                                    folder
                                } else {
                                    folder + "/"
                                });
                            }
                            BreadcrumbEditEvent::Changed(text) => {
                                dialog.editing = Some(text.chars().take(4096).collect());
                            }
                            BreadcrumbEditEvent::Cancel => dialog.editing = None,
                            BreadcrumbEditEvent::Commit => {
                                let typed = dialog.editing.take().unwrap_or_default();
                                return Task::batch([focus, dialog.go_typed(window, &typed)]);
                            }
                        }
                        return Task::batch([focus, scroll_to(window, 0.0)]);
                    }
                    Message::NewFolder(_, name) => {
                        let opening = dialog.new_folder.is_none() && name.is_some();
                        dialog.renaming = None;
                        dialog.new_folder =
                            name.map(|n| n.chars().filter(|c| *c != '/').take(255).collect());
                        dialog.notice = None;
                        if opening {
                            return focus(window, iced::widget::Id::new(NEW_FOLDER));
                        }
                    }
                    Message::CreateFolder(_) => {
                        return dialog.create_folder(window);
                    }
                    Message::Recent(_) => {
                        dialog.recent = true;
                        dialog.changing = None;
                        dialog.query.clear();
                        dialog.model.set_query("");
                        return Task::batch([dialog.load(window), scroll_to(window, 0.0)]);
                    }
                    Message::Grid(_) => {
                        dialog.grid = !dialog.grid;
                        dialog.last_click = None;
                        return scroll_to(window, 0.0);
                    }
                    _ => {}
                }
            }
        }
        Task::none()
    }

    fn consent_view<'a>(
        &'a self,
        window: window::Id,
        consent: &'a Consent,
    ) -> Element<'a, Message> {
        let palette = self.tokens().palette.clone();
        let (content, buttons) = self.consent_parts(window, consent);
        container(column![fitted(content), buttons].spacing(CONSENT_SPACING))
            .padding(CONSENT_PADDING)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(palette.surface.into()),
                ..Default::default()
            })
            .into()
    }

    fn consent_parts<'a>(
        &'a self,
        window: window::Id,
        consent: &'a Consent,
    ) -> (Element<'a, Message>, Element<'a, Message>) {
        let palette = self.tokens().palette.clone();
        let request = &consent.request;
        let title = request.title.text();
        let mut content = column![
            row![
                enzui_widgets::icon::enz_icon(CONSENT_ICON)
                    .size(22.0)
                    .into_element(),
                enz_text(if title.is_empty() {
                    format!("{} · {}", tr("shell-allow"), request.app_id)
                } else {
                    title
                })
                .size(TextSize::Title3)
                .weight_rung(enzui_theme::WeightRung::Semibold)
                .into_element(),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(10);
        for line in [request.subtitle.text(), request.body.text()] {
            if !line.is_empty() {
                content = content.push(
                    enz_text(line.clone())
                        .muted_on(palette.surface)
                        .into_element(),
                );
            }
        }
        if !request.app_id.is_empty() {
            content = content.push(
                enz_text(tr!("shell-app-2", "arg0" => request.app_id.clone()))
                    .size(TextSize::Footnote)
                    .muted_on(palette.surface)
                    .into_element(),
            );
        }
        for (index, choice) in request.choices.iter().enumerate() {
            content = content.push(
                enzui_widgets::checkbox::enz_checkbox(
                    choice.checked,
                    choice.label.clone(),
                    move |checked| Message::Choice(window, index, checked),
                )
                .id(format!("access-choice-{}", choice.id).into())
                .into_element(),
            );
        }
        let buttons = row![
            Space::new().width(Length::Fill),
            enz_button(request.deny_label.text(), Message::Grant(window, false))
                .kind(ButtonKind::Secondary)
                .id("access-deny".into())
                .into_element(),
            enz_button(request.grant_label.text(), Message::Grant(window, true))
                .id("access-grant".into())
                .enabled(consent.gate.armed())
                .into_element(),
        ]
        .spacing(8);
        (content.into(), buttons.into())
    }

    fn place_row<'a>(
        &self,
        label: String,
        icon: &'static str,
        message: Message,
        current: bool,
    ) -> Element<'a, Message> {
        let content = row![
            enzui_widgets::icon::enz_icon(icon)
                .size(16.0)
                .into_element(),
            enz_text(label.clone()).single_line_elided().into_element()
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        enzui_widgets::list_row_surface::enz_list_row_surface(content, message)
            .selectable(true)
            .selected(current)
            .label(label)
            .width(Length::Fill)
            .into_element()
    }

    fn sidebar<'a>(&self, window: window::Id, dialog: &'a Dialog) -> Element<'a, Message> {
        let palette = self.tokens().palette.clone();
        let heading = |text: &'static str| -> Element<'a, Message> {
            container(
                enz_text(text)
                    .size(TextSize::Footnote)
                    .weight_rung(enzui_theme::WeightRung::Semibold)
                    .muted_on(palette.surface_alt)
                    .into_element(),
            )
            .padding(iced::Padding {
                top: 12.0,
                right: 10.0,
                bottom: 4.0,
                left: 10.0,
            })
            .into()
        };
        let mut sidebar = column![].spacing(2);
        if dialog.request.kind == Kind::Open && !dialog.picks_folders() {
            sidebar = sidebar.push(self.place_row(
                tr("shell-recent").into(),
                RECENT_ICON,
                Message::Recent(window),
                dialog.recent,
            ));
        }
        for place in &dialog.standard {
            sidebar = sidebar.push(self.place_row(
                place.label.clone(),
                place.icon,
                Message::Go(window, place.path.clone()),
                !dialog.recent && dialog.folder == place.path,
            ));
        }
        if !dialog.pinned.is_empty() {
            sidebar = sidebar.push(heading(tr("shell-pinned")));
            for place in &dialog.pinned {
                sidebar = sidebar.push(self.place_row(
                    place.label.clone(),
                    place.icon,
                    Message::Go(window, place.path.clone()),
                    !dialog.recent && dialog.folder == place.path,
                ));
            }
        }
        sidebar = sidebar.push(heading(tr("shell-devices")));
        if let Some(drives) = &self.drives {
            for drive in drives {
                let item = self.place_row(
                    drive.label.clone(),
                    "usb",
                    Message::DriveAction(window, drive.path.clone(), false),
                    drive.mount.as_ref() == Some(&dialog.folder) && !dialog.recent,
                );
                let mut device = row![item].align_y(Alignment::Center);
                if drive.mount.is_some() {
                    let eject = tr("shell-eject");
                    device = device.push(
                        enz_toolbar_icon(
                            "arrow-up-from-line",
                            Message::DriveAction(window, drive.path.clone(), true),
                        )
                        .id(format!("chooser-eject-{}", drive.path).into())
                        .aria_label(format!("{eject} {}", drive.label))
                        .tooltip(eject)
                        .into_element(),
                    );
                }
                sidebar = sidebar.push(device);
            }
        }
        for place in &dialog.devices {
            if self.drives.is_some() && place.icon == "usb" {
                continue;
            }
            sidebar = sidebar.push(self.place_row(
                place.label.clone(),
                place.icon,
                Message::Go(window, place.path.clone()),
                !dialog.recent && dialog.folder == place.path,
            ));
        }
        enzui_widgets::scrollable(container(sidebar).padding(8))
            .height(Length::Fill)
            .into()
    }

    fn toolbar<'a>(&self, window: window::Id, dialog: &'a Dialog) -> Element<'a, Message> {
        let palette = self.tokens().palette.clone();
        let home = home();
        let path: Element<'a, Message> = if dialog.recent && dialog.editing.is_none() {
            container(
                enz_text(tr("shell-recent-files"))
                    .weight_rung(enzui_theme::WeightRung::Semibold)
                    .into_element(),
            )
            .padding([0, 8])
            .width(Length::Fill)
            .into()
        } else {
            let (labels, _) = places::trail(&dialog.folder, &home);
            enz_breadcrumb(labels, move |index| Message::Crumb(window, index))
                .id(PATH_BAR)
                .separator("›")
                .max_visible(4)
                .tokens(BreadcrumbTokens::from_palette(&palette))
                .editable(
                    dialog.editing.is_some(),
                    dialog.editing.clone().unwrap_or_default(),
                    move |event| Message::PathEdit(window, event),
                )
                .into_element()
        };
        let can_make_folders = !dialog.recent;
        let bar = row![
            enz_toolbar_icon("arrow-up", Message::Up(window))
                .id("chooser-up".into())
                .aria_label(tr("shell-enclosing-folder"))
                .tooltip(tr("shell-enclosing-folder"))
                .enabled(!dialog.recent && dialog.folder.parent().is_some())
                .into_element(),
            container(path).width(Length::Fill),
            enz_toolbar_icon(
                "folder-plus",
                Message::NewFolder(window, Some(String::new()))
            )
            .id("chooser-add-folder".into())
            .aria_label(tr("shell-new-folder"))
            .tooltip(tr("shell-new-folder-ctrl-shift-n"))
            .enabled(can_make_folders)
            .into_element(),
            enz_toolbar_icon(
                if dialog.grid { "list" } else { "layout-grid" },
                Message::Grid(window)
            )
            .id("chooser-view".into())
            .aria_label(if dialog.grid {
                tr("shell-show-as-a-list")
            } else {
                tr("shell-show-as-icons")
            })
            .tooltip(if dialog.grid {
                tr("shell-show-as-a-list")
            } else {
                tr("shell-show-as-icons")
            })
            .into_element(),
            enz_toolbar_icon(
                if dialog.model.show_hidden() {
                    "eye-off"
                } else {
                    "eye"
                },
                Message::Hidden(window)
            )
            .id("chooser-hidden".into())
            .aria_label(if dialog.model.show_hidden() {
                tr("shell-hide-hidden-files")
            } else {
                tr("shell-show-hidden-files")
            })
            .tooltip(if dialog.model.show_hidden() {
                tr("shell-hide-hidden-files")
            } else {
                tr("shell-show-hidden-files")
            })
            .into_element(),
        ]
        .spacing(8)
        .width(Length::Fill)
        .align_y(Alignment::Center);
        bar.into()
    }

    fn search_row<'a>(
        &self,
        window: window::Id,
        dialog: &'a Dialog,
        compact: bool,
    ) -> Element<'a, Message> {
        let search = enz_search_field(&dialog.query, move |query| Message::Query(window, query))
            .placeholder(if dialog.recent {
                tr("shell-search-recent-files")
            } else {
                tr("shell-search-this-folder")
            })
            .on_clear(Message::Query(window, String::new()))
            .on_submit(Message::SearchSubmit(window))
            .id(iced::widget::Id::new(SEARCH))
            .into_element();
        // List columns sort by their headers; icons and narrow lists need a menu.
        if !compact && !dialog.grid {
            return container(search).width(Length::Fill).into();
        }
        let keys = [SortKey::Name, SortKey::Modified, SortKey::Size];
        let labels: Vec<_> = keys.iter().map(|key| key.label()).collect();
        let sort = enzui_widgets::combo_box::enz_combo_box(
            "",
            labels.clone(),
            None,
            move |label: String| {
                let index = labels.iter().position(|name| *name == label).unwrap_or(0);
                Message::Sort(window, keys[index])
            },
        )
        .selected_index(keys.iter().position(|key| *key == dialog.model.sort_key()))
        .width(112)
        .id("chooser-sort".into())
        .into_element();
        row![container(search).width(Length::Fill), sort]
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
    }

    fn preview<'a>(&self, dialog: &'a Dialog) -> Option<Element<'a, Message>> {
        let [path] = dialog.selected.as_slice() else {
            return None;
        };
        let entry = dialog.model.entry_at(path)?;
        let palette = self.tokens().palette.clone();
        let image = !entry.is_navigable()
            && !entry.is_link()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
            && entry.size <= 64 << 20;
        let picture: Element<'a, Message> = if image {
            iced::widget::image(iced::widget::image::Handle::from_path(path))
                .content_fit(iced::ContentFit::Contain)
                .width(Length::Fill)
                .height(Length::Fixed(180.0))
                .into()
        } else {
            container(
                enzui_widgets::icon::enz_icon(entry.icon_name())
                    .size(72.0)
                    .into_element(),
            )
            .center_x(Length::Fill)
            .padding([24, 0])
            .into()
        };
        let mut details = column![
            picture,
            enz_text(entry.name.clone())
                .weight_rung(enzui_theme::WeightRung::Semibold)
                .wrap(true)
                .into_element()
        ]
        .spacing(10);
        let mut facts: Vec<String> = Vec::new();
        facts.push(enzui_widgets::file_browser::kind_label(entry));
        if !entry.is_navigable() && !entry.is_broken_link() {
            facts.push(enzui_widgets::file_browser::format_bytes(entry.size));
        }
        if let Some(modified) = entry.modified {
            let when = enzimos_shell::i18n::local_timestamp(
                chrono::DateTime::<chrono::Utc>::from(modified),
                dialog.clock_24h,
            );
            facts.push(tr!("shell-modified", "arg0" => when));
        }
        if dialog.recent
            && let Some(parent) = path.parent()
        {
            facts.push(tr!("shell-in", "arg0" => format!("{:}", parent.display())));
        }
        for fact in facts {
            details = details.push(
                enz_text(fact)
                    .size(TextSize::Footnote)
                    .muted_on(palette.surface)
                    .wrap(true)
                    .into_element(),
            );
        }
        Some(
            container(details)
                .width(Length::Fill)
                .padding(iced::Padding {
                    top: 4.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 12.0,
                })
                .into(),
        )
    }

    fn view(&self, window: window::Id) -> Element<'_, Message> {
        i18n::localizer().view(|| {
        if let Some(dialog) = self.scans.get(&window) {
            return dialog_chrome(window, tr("shell-scan-title").into(), Some("scan"), move || dialog.view(window));
        }
        if let Some(dialog) = self.prints.get(&window) {
            let tokens = self.tokens();
            return dialog_chrome(window, dialog.title().to_owned(), Some("printer"), move || dialog.view(window, tokens));
        }
        if let Some(consent) = self.consents.get(&window) {
            return self.consent_view(window, consent);
        }
        if let Some(prompt) = self.prompts.get(&window) {
            let tokens = self.tokens();
            return dialog_chrome(window, prompt.title(), None, move || prompt.view(window, tokens.clone()));
        }
        let Some(dialog) = self.dialogs.get(&window) else { return Space::new().into() };
        let title = dialog.title();
        let compact_width = self.themes.text_scale().apply_px(560.0);
        let base = enz_app_shell_sized(move |width| self.chooser_content(window, dialog, width < compact_width))
            .layout(ShellLayout::TitlebarSidebarContent)
            .breakpoints(self.tokens().breakpoints)
            .state(dialog.nav)
            .on_sidebar_state(move |state| Message::Sidebar(window, state))
            .on_window_gesture(move |command| Message::Window(window, command))
            .titlebar(move || {
                enz_title_bar()
                    .id(format!("chooser-{window}"))
                    .push(self.toolbar(window, dialog))
                    .into_element()
            })
            .sidebar_titlebar({
                let title = title.clone();
                move || enz_title_bar().title(title.clone()).id(format!("chooser-sidebar-{window}")).into_element()
            })
            .sidebar_label(title)
            .sidebar(move || self.sidebar(window, dialog))
            .into_element();
        let base = enz_optional_point_context_menu_host(
            base,
            dialog.menu.as_ref().map(|menu| (&menu.model, &menu.state)),
            move |event| Message::Menu(window, event),
        ).into_element();
        if dialog.replacing.is_empty() {
            base
        } else {
            let title = if dialog.replacing.len() == 1 {
                tr!("shell-replace-2", "arg0" => dialog.replacing[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
            } else {
                tr!("shell-replace-existing-files", "arg0" => format!("{:}", dialog.replacing.len()))
            };
            use enzui_core::modal::DismissCause;
            use enzui_widgets::confirm_dialog::{ConfirmDialogEvent, enz_confirm_dialog};
            enz_confirm_dialog(
                title,
                tr("shell-chooser-replace-description"),
                &dialog.replace_state,
                move |event| match event {
                    ConfirmDialogEvent::Resolved(DismissCause::DefaultAction) => Message::Replace(window),
                    ConfirmDialogEvent::Resolved(_) => Message::DismissReplace(window),
                    event => Message::ReplaceFocus(window, event),
                },
            )
            .cancel_label(tr("shell-cancel"))
            .confirm_label(tr("shell-replace"))
            .confirm_kind(ButtonKind::Destructive)
            .id_prefix("chooser-replace")
            .into_host(base)
        }
        })
    }

    fn chooser_content<'a>(&'a self, window: window::Id, dialog: &'a Dialog, compact: bool) -> Element<'a, Message> {
        let palette = self.tokens().palette.clone();
        let request = &dialog.request;
        let accept = request.accept_label.clone().unwrap_or_else(|| {
            match request.kind {
                Kind::Open if request.directory => tr("shell-choose"),
                Kind::Open => tr("shell-open"),
                Kind::Save | Kind::SaveFiles => tr("shell-save"),
            }
            .to_owned()
        });

        // Preserve name width by dropping metadata and then the preview as space narrows.
        let files = iced::widget::responsive(move |size| -> Element<'_, Message> {
            // Larger text needs a wider list for the same columns.
            let scaled = |px: f32| enzui_theme::text_scale::effective().apply_px(px);
            let preview = (!dialog.grid && size.width >= scaled(720.0))
                .then(|| self.preview(dialog))
                .flatten();
            let room = size.width - if preview.is_some() { 176.0 } else { 0.0 };
            // The metadata columns take 340 px; keep at least 180 px for names.
            let columns = if room >= scaled(520.0) {
                DEFAULT_COLUMNS
            } else if room >= scaled(360.0) {
                &[FileColumn::Modified][..]
            } else {
                &[]
            };
            let empty = if dialog.loading {
                tr("shell-chooser-loading-folder")
            } else if dialog.listing_error == Some(std::io::ErrorKind::PermissionDenied) {
                tr("shell-chooser-folder-permission")
            } else if dialog.listing_error.is_some() {
                tr("shell-chooser-folder-unavailable")
            } else if dialog.recent {
                tr("shell-no-recently-used-files")
            } else if !dialog.query.is_empty() {
                tr("shell-nothing-here-matches")
            } else if dialog.picks_folders() {
                tr("shell-no-folders-here")
            } else {
                tr("shell-no-matching-files-here")
            };
            let columns_in_grid = enzui_widgets::file_browser::grid_columns_for_width(room, tile_size());
            dialog.grid_columns.set(columns_in_grid);
            dialog.viewport_height.set((size.height - if dialog.grid { 0.0 } else { list_row_height() }).max(0.0));
            let browser = enz_file_browser(&dialog.model)
                .view_mode(if dialog.grid { FileBrowserView::Grid } else { FileBrowserView::List })
                .columns(columns.to_vec())
                .selected(dialog.selected.clone())
                .cursor(dialog.cursor.clone())
                .accent_selection(true)
                .tile_size(tile_size())
                .grid_columns(columns_in_grid)
                .tile_image(|entry| image_for(entry, 44.0))
                .scroll(dialog.scroll.clone())
                .scroll_id(iced::widget::Id::new(LIST))
                .on_click_with_modifiers(move |path, at, modifiers| Message::Click(window, path, at, modifiers))
                .on_activate(move |path| Message::Activate(window, path))
                .on_select(move |path| Message::Select(window, path))
                .on_sort(move |key| Message::Sort(window, key))
                .on_context(move |path, at| Message::Context(window, path, at))
                .empty_title(empty)
                .into_element();
            let mut body = row![container(browser).width(Length::Fill).height(Length::Fill)];
            if let Some(preview) = preview {
                body = body.push(container(preview).width(176).height(Length::Fill));
            }
            Element::from(body.height(Length::Fill))
        });

        let mut main = column![].spacing(10).width(Length::Fill).height(Length::Fill);
        if let Some((_, name)) = &dialog.renaming {
            main = main.push(row![
                enz_text_field("", tr("shell-chooser-rename"), name, move |name| Message::RenameDraft(window, name))
                    .on_submit(Message::Rename(window)).id(RENAME.into()).into_element(),
                enz_button(tr("shell-chooser-rename"), Message::Rename(window))
                    .id("chooser-rename-confirm".into()).into_element(),
            ].spacing(8).align_y(Alignment::Center));
        }
        if let Some(name) = &dialog.new_folder {
            main = main.push(
                row![
                    enzui_widgets::icon::enz_icon("folder-plus").size(18.0).into_element(),
                    enz_text_field("", enzimos_shell::i18n::current().text("shell-new-folder-name"), name, move |name| Message::NewFolder(window, Some(name)))
                        .on_submit(Message::CreateFolder(window))
                        .id(NEW_FOLDER.into())
                        .into_element(),
                    enz_button(enzimos_shell::i18n::tr("shell-create"), Message::CreateFolder(window)).id("chooser-create-folder".into()).enabled(dialog.folder_name_problem(name).is_none()).into_element(),
                    enz_toolbar_icon("x", Message::NewFolder(window, None)).aria_label(tr("shell-don-t-make-a-folder")).tooltip("").into_element(),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        main = main.push(container(files).height(Length::Fill));

        let mut fields = row![].spacing(12).align_y(Alignment::Center);
        let mut footer = row![].spacing(12).align_y(Alignment::Center);
        if request.kind == Kind::Save {
            fields = fields.push(
                container(enz_text_field("", enzimos_shell::i18n::current().text("shell-file-name"), &dialog.name, move |name| Message::Name(window, name)).on_submit(Message::Accept(window)).id(NAME.into()).into_element())
                    .width(Length::FillPortion(3)),
            );
        }
        if request.kind == Kind::SaveFiles && !request.files.is_empty() {
            fields = fields.push(enz_text(enzimos_shell::i18n::count("portal-saves-files", request.files.len())).size(TextSize::Footnote).muted_on(palette.surface).into_element());
        }
        if !request.filters.is_empty() && !dialog.picks_folders() {
            let mut names: Vec<String> = request.filters.iter().map(|f| f.name.clone()).collect();
            // Apps often offer their own "All files"; one is enough.
            let count = request.filters.len();
            if !names.iter().any(|name| name.eq_ignore_ascii_case(enzimos_shell::i18n::tr("shell-all-files"))) {
                names.push(tr("shell-all-files").to_owned());
            }
            let selected = Some(dialog.filter.filter(|i| *i < count).unwrap_or(count));
            fields = fields.push(
                enzui_widgets::combo_box::enz_combo_box("", names, None, move |name: String| {
                    let index = request.filters.iter().position(|f| f.name == name);
                    Message::Filter(window, index)
                })
                .selected_index(selected)
                .width(160)
                .id("chooser-file-type".into())
                .into_element(),
            );
        }
        footer = footer.push(Space::new().width(Length::Fill));
        footer = footer
            .push(enz_button(tr("shell-cancel"), Message::Cancel(window)).kind(ButtonKind::Secondary).id("chooser-cancel".into()).into_element())
            .push(enz_button(accept, Message::Accept(window)).kind(ButtonKind::Accent).id("chooser-accept".into())
                .enabled(dialog.gate.armed() && dialog.can_accept()).into_element());
        let problem = (request.kind != Kind::Open && !dialog.name.trim().is_empty() || request.kind == Kind::SaveFiles)
            .then(|| dialog.choice().err())
            .flatten();
        let count = dialog.model.visible_len();
        let count_label = if dialog.selected.is_empty() {
            i18n::count("shell-chooser-item-count", count)
        } else {
            tr!("shell-chooser-selection-count", "selected" => dialog.selected.len(), "count" => count)
        };
        let mut bottom = column![enz_text(count_label).size(TextSize::Footnote).into_element()].spacing(6);
        for (index, choice) in request.choices.iter().enumerate() {
            let field: Element<'_, Message> = if choice.options.is_empty() {
                enzui_widgets::checkbox::enz_checkbox(
                    choice.value == "true", choice.label.clone(),
                    move |checked| Message::FileChoice(window, index, checked.to_string()),
                ).id(format!("chooser-choice-{index}").into()).into_element()
            } else {
                let labels = choice.options.iter().map(|(_, label)| label.clone()).collect();
                enzui_widgets::combo_box::enz_combo_box(choice.label.clone(), labels, None, move |_| {
                    Message::FileChoice(window, index, String::new())
                })
                .on_select_index(move |item| Message::FileChoice(window, index, choice.options[item].0.clone()))
                .selected_index(choice.options.iter().position(|(id, _)| *id == choice.value))
                .id(format!("chooser-choice-{index}").into())
                .into_element()
            };
            bottom = bottom.push(field);
        }
        if dialog.sensitive {
            bottom = bottom.push(
                row![
                    enzui_widgets::icon::enz_icon("triangle-alert").size(14.0).into_element(),
                    enz_text(tr("shell-chooser-sensitive-folder")).size(TextSize::Footnote).into_element(),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        if let Some(notice) = dialog.notice.clone().or(problem) {
            bottom = bottom.push(enz_text(notice).size(TextSize::Footnote).into_element());
        }
        if request.kind != Kind::Open || (!request.filters.is_empty() && !dialog.picks_folders()) {
            bottom = if compact {
                bottom.push(fields).push(footer)
            } else {
                bottom.push(row![fields, footer].spacing(12).align_y(Alignment::Center))
            };
        } else {
            bottom = bottom.push(footer);
        }

        column![self.search_row(window, dialog, compact), main, bottom]
            .spacing(12)
            .padding(iced::Padding { top: 4.0, right: 16.0, bottom: 14.0, left: 16.0 })
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            if self.dialogs.is_empty() {
                Subscription::none()
            } else {
                iced::time::every(std::time::Duration::from_secs(2)).map(|_| Message::DriveTick)
            },
            Subscription::run(portal).map(Message::Portal),
            self.themes
                .subscription()
                .map(|event| Message::Theme(Box::new(event))),
            window::close_requests().map(Message::Closed),
            window::resize_events().map(|(window, size)| Message::Resized(window, size)),
            window::events().filter_map(|(id, event)| {
                matches!(event, window::Event::Focused).then_some(Message::Focused(id))
            }),
            iced::event::listen_with_interest(
                iced::event::Interest::KEYBOARD,
                |event, status, window| match (event, status) {
                    (
                        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                            key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                            ..
                        }),
                        iced::event::Status::Captured,
                    ) => Some(Message::PromptEscape(window)),
                    (
                        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                            key,
                            physical_key,
                            modifiers,
                            ..
                        }),
                        iced::event::Status::Ignored,
                    ) => Some(Message::Key(
                        window,
                        shortcut_key(key, physical_key, modifiers),
                        modifiers,
                    )),
                    _ => None,
                },
            ),
        ])
    }
}

// The window that a message would act in before the user could have seen it; only
// cancelling, denying and portal traffic pass before the dialog is armed.
fn acting_window(message: &Message) -> Option<window::Id> {
    use iced::keyboard::{Key, key::Named};
    match message {
        Message::Portal(_)
        | Message::Theme(_)
        | Message::DriveTick
        | Message::DriveList(..)
        | Message::Click(..)
        | Message::Name(..)
        | Message::Query(..)
        | Message::PathEdit(..)
        | Message::DriveDone(..)
        | Message::CopyDone(..)
        | Message::Listed(..)
        | Message::Places(..)
        | Message::Typed(..)
        | Message::Checked(..)
        | Message::Changed(..)
        | Message::Resized(..)
        | Message::DismissReplace(..)
        | Message::ReplaceFocus(..)
        | Message::ChooserParent(..)
        | Message::ConsentParent(..)
        | Message::PromptParent(..)
        | Message::PromptToken(..)
        | Message::PromptEscape(_)
        | Message::Shown(_)
        | Message::Focused(_)
        | Message::Armed
        | Message::Window(..)
        | Message::Sidebar(..)
        | Message::Cancel(_)
        | Message::Closed(_)
        | Message::Scan(_, scan::Action::Ready(_) | scan::Action::Found(_) | scan::Action::Acquired(..) | scan::Action::Saved(_) | scan::Action::Opened(_))
        | Message::PrintSurface(..)
        | Message::Grant(_, false)
        // Typing and moving through the apps answers nothing yet.
        | Message::Prompt(_, prompt::Action::Apps(AppChooserEvent::Search(_) | AppChooserEvent::Move(_)))
        | Message::Key(_, Key::Named(Named::Escape), _) => None,
        Message::Prompt(window, _)
        | Message::Go(window, _)
        | Message::Up(window)
        | Message::Activate(window, _)
        | Message::Select(window, _)
        | Message::Sort(window, _)
        | Message::Filter(window, _)
        | Message::Hidden(window)
        | Message::Accept(window)
        | Message::Replace(window)
        | Message::Key(window, ..)
        | Message::Scan(window, _)
        | Message::PrintAccept(window)
        | Message::PrintEdit(window, _)
        | Message::Grant(window, true)
        | Message::Choice(window, ..)
        | Message::SearchSubmit(window)
        | Message::FileChoice(window, ..)
        | Message::Refresh(window)
        | Message::Crumb(window, _)
        | Message::NewFolder(window, _)
        | Message::CreateFolder(window)
        | Message::Recent(window)
        | Message::Grid(window)
        | Message::DriveAction(window, ..)
        | Message::Context(window, ..)
        | Message::Menu(window, ..)
        | Message::RenameDraft(window, ..)
        | Message::Rename(window) => Some(*window),
    }
}

// Portal windows an app opens draw the same title bar as the app itself, so the
// compositor adds none of its own.
fn chrome_settings(application_id: &str, layout: ShellLayout) -> window::Settings {
    let mut settings = enz_window_settings(layout);
    settings.exit_on_close_request = false;
    settings.platform_specific.application_id = application_id.into();
    settings
}

// Dialog heights follow their content up to this cap; longer content scrolls.
const MAX_DIALOG_HEIGHT: f32 = 560.0;
const MIN_DIALOG_HEIGHT: f32 = 120.0;
const BODY_PADDING: iced::Padding = iced::Padding {
    top: 4.0,
    right: 12.0,
    bottom: 16.0,
    left: 12.0,
};
const PROMPT_SPACING: f32 = 14.0;
const PRINT_SPACING: f32 = 18.0;
const CONSENT_PADDING: f32 = 20.0;
const CONSENT_SPACING: f32 = 20.0;

fn dialog_body<'a>(
    content: Element<'a, Message>,
    footer: Element<'a, Message>,
    spacing: f32,
) -> Element<'a, Message> {
    container(column![content, footer].spacing(spacing))
        .padding(BODY_PADDING)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn fitted<'a>(content: Element<'a, Message>) -> Element<'a, Message> {
    enzui_widgets::scrollable(content).height(Length::Fill).into()
}

// Measure before mapping because only the Shell can request a resize after compositor configure.
struct Measurer(iced::Renderer);

impl Measurer {
    fn new() -> Option<Self> {
        use iced::advanced::renderer::{Headless, Settings};
        iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            Settings::default(),
            Some("tiny-skia"),
        ))
        .map(Self)
    }

    fn height(&self, mut element: Element<'_, Message>, width: f32) -> f32 {
        use iced::advanced::layout::{Limits, Measure};
        use iced::advanced::widget::Tree;
        // A new tree has no children until it is reconciled with the widget.
        let mut tree = Tree::new(element.as_widget());
        tree.diff(element.as_widget_mut());
        let limits = Limits::new(iced::Size::ZERO, iced::Size::new(width, f32::INFINITY));
        element
            .as_widget_mut()
            .measure(&mut tree, &self.0, &limits)
            .size()
            .height
    }

    fn dialog_height(
        &self,
        content: Element<'_, Message>,
        footer: Element<'_, Message>,
        width: f32,
        padding: iced::Padding,
        spacing: f32,
        chrome: f32,
    ) -> f32 {
        let inner = width - padding.left - padding.right;
        let body = self.height(content, inner) + spacing + self.height(footer, inner);
        (chrome + padding.top + padding.bottom + body)
            .clamp(MIN_DIALOG_HEIGHT, MAX_DIALOG_HEIGHT)
            .ceil()
    }
}

fn titlebar_height() -> f32 {
    ShellTokens::default().titlebar_height
}

fn dialog_chrome<'a>(
    window: window::Id,
    title: String,
    icon: Option<&'static str>,
    body: impl Fn() -> Element<'a, Message> + 'a,
) -> Element<'a, Message> {
    enz_app_shell(body)
        .layout(ShellLayout::TitlebarContent)
        .tokens(ShellTokens::default().gap(0.0))
        .on_window_gesture(move |command| Message::Window(window, command))
        .titlebar(move || {
            let bar = enz_title_bar().title(title.clone()).id(format!("portal-dialog-{window}"));
            match icon {
                Some(icon) => bar.app_icon(icon),
                None => bar,
            }
            .into_element()
        })
        .into_element()
}

const CONSENT_ICON: &str = "shield-question-mark";
const RECENT_ICON: &str = "clock";

fn portal() -> impl iced::futures::Stream<Item = Incoming> {
    iced::stream::channel(8, async move |mut output| {
        use iced::futures::SinkExt;
        let (events, mut incoming) = mpsc::unbounded_channel();
        let forward = async {
            while let Some(event) = incoming.recv().await {
                if output
                    .send(Incoming(Arc::new(Mutex::new(Some(event)))))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        };
        tokio::select! {
            result = desktop_portal::renderer::connect(events) => {
                if let Err(error) = result {
                    eprintln!("enzimos-portal: {error}");
                    std::process::exit(1);
                }
            }
            () = forward => {}
        }
    })
}

fn main() -> iced::Result {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new("--dialog")) {
        if let Err(error) = desktop_portal::renderer::serve() {
            eprintln!("enzimos-portal: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if let Err(error)=desktop_portal::renderer::prepare() {
        eprintln!("Portal renderer unavailable: {error}");
        std::process::exit(1);
    }
    enzimos_shell::polkit_agent::exit_with_parent();
    i18n::initialize();
    enzui_widgets::app_setup::run_with_services(
        iced::daemon(App::new, App::update, App::view)
            .title(|app: &App, window| app.window_title(window))
            .theme(|app: &App, _| app.tokens().iced_theme())
            .subscription(App::subscription),
        enzui_widgets::app_setup::AppServices::default()
            .localizer(enzimos_shell::i18n::localizer().clone()),
    )
}

#[cfg(test)]
#[path = "enzimos-portal/chooser_tests.rs"]
mod tests;

/// With Ctrl held, a non-Latin layout's letter becomes the Latin letter at the
/// same key position, so shortcuts work as on a Latin layout.
fn shortcut_key(
    key: iced::keyboard::Key,
    physical_key: iced::keyboard::key::Physical,
    modifiers: iced::keyboard::Modifiers,
) -> iced::keyboard::Key {
    use iced::keyboard::Key;
    match &key {
        Key::Character(text)
            if modifiers.command() && text.chars().next().is_some_and(|c| c >= '\u{370}') =>
        {
            key.to_latin(physical_key)
                .map_or(key, |latin| Key::Character(latin.to_string().into()))
        }
        _ => key,
    }
}
