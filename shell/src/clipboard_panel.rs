//! The clipboard history's panel: what was copied on one side, the selected copy in full on
//! the other. It pastes into the window that had the keyboard before.

use crate::{Message as ShellMessage, Shell, shell_osd::Note};
use enzimos_shell::{
    clipboard::{
        content::{Content, Mime},
        entries::{Entries, Entry, Look},
        preferences::Preferences,
        transport::Authority,
    },
    compositor::Compositor,
    search::WindowTarget,
};
use iced::{
    Point, Size, Subscription, Task,
    keyboard::{Key, Modifiers, key::Named},
    widget::image::Handle,
};
use std::{rc::Rc, sync::Arc, time::Duration, time::Instant};

pub(crate) mod picker;
mod view;

const BODY: Size = Size::new(576.0, 438.0);
const EMPTY_HEIGHT: f32 = 250.0;
const PICTURE_SIDE: u32 = 640;
/// How long the pointer may cross other rows on its way to the preview.
const AIM: Duration = Duration::from_millis(160);

/// Entries in the order the list shows them.
#[derive(Default)]
pub(crate) struct Rows(Vec<Entry>);

/// What the preview needs from the disk or a decoder.
#[derive(Clone)]
pub(crate) enum Detail {
    Picture(Handle),
    /// File names and whether each is a folder.
    Files(Vec<(String, bool)>),
}

/// An entry on its way to the clipboard while the panel closes.
struct Handover {
    request: u64,
    paste: bool,
    mime: Mime,
    ready: bool,
    closed: bool,
}

pub(crate) struct State {
    pub(crate) entries: Entries,
    /// The desktop's own right to put an entry back on the clipboard.
    pub(crate) authority: Arc<Authority>,
    paused: bool,
    /// The last copy was too large to keep.
    too_large: bool,
    query: String,
    rows: Rc<Rows>,
    selected: Option<u64>,
    detail: Option<(u64, Detail)>,
    menu: bool,
    offset: f32,
    height: std::cell::Cell<f32>,
    hovered: Option<u64>,
    pointer: Option<Point>,
    aiming: bool,
    aim: u64,
    /// The arrow keys moved the selection since the pointer last moved.
    by_keyboard: bool,
    by_touch: bool,
    /// The window that had the keyboard when the panel was asked for.
    origin: Option<WindowTarget>,
    handover: Option<Handover>,
    pub(crate) picker: picker::Picker,
}
impl Default for State {
    fn default() -> Self {
        Self {
            entries: Entries::default(),
            authority: Arc::new(Authority::new(true)),
            paused: false,
            too_large: false,
            query: String::new(),
            rows: Rc::default(),
            selected: None,
            detail: None,
            menu: false,
            offset: 0.0,
            height: std::cell::Cell::new(0.0),
            hovered: None,
            pointer: None,
            aiming: false,
            aim: 0,
            by_keyboard: false,
            by_touch: false,
            origin: None,
            handover: None,
            picker: Default::default(),
        }
    }
}
impl State {
    /// Whether copies are recorded now.
    pub(crate) fn collects(&self, preferences: Preferences) -> bool {
        preferences.enabled && !self.paused
    }
    fn selected(&self) -> Option<&Entry> {
        let id = self.selected?;
        self.rows.0.iter().find(|entry| entry.id == id)
    }
}

#[derive(Clone)]
pub(crate) enum Message {
    Query(String),
    Key(Key, Modifiers),
    Pointer(Point),
    Touch,
    Enter(u64),
    Leave(u64),
    Aimed(u64),
    Press(u64),
    Paste,
    Copy,
    Pin,
    Remove,
    Menu(bool),
    Pause(bool),
    Clear,
    Settings,
    Scrolled(f32),
    Loaded(u64, Option<Detail>),
    Origin(Option<WindowTarget>),
    Closed(u64),
    Done(Note),
}
impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ClipboardPanelMessage")
    }
}
fn message(value: Message) -> ShellMessage {
    ShellMessage::ClipboardPanel(value)
}

impl Shell {
    pub(crate) fn toggle_clipboard_panel(&mut self) -> Task<ShellMessage> {
        self.plugin_message(crate::plugin_panel::Message::Toggle(
            enzimos_shell::bar_layout::CLIPBOARD.into(),
        ))
    }
    pub(crate) fn clipboard_panel_size(&self) -> Size {
        if self.clipboard.entries.is_empty() {
            Size::new(BODY.width, EMPTY_HEIGHT)
        } else {
            BODY
        }
    }
    pub(crate) fn clipboard_panel_subscription(&self) -> Subscription<ShellMessage> {
        if self.clipboard_pane().is_none() {
            return Subscription::none();
        }
        iced::event::listen_with(|event, status, _| {
            let handled = status == iced::event::Status::Captured;
            Some(message(match event {
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key, modifiers, ..
                }) => match key.as_ref() {
                    Key::Named(Named::ArrowUp | Named::ArrowDown) => Message::Key(key, modifiers),
                    Key::Named(Named::Delete) => Message::Key(key, modifiers),
                    Key::Named(Named::Enter) if !handled => Message::Key(key, modifiers),
                    _ => return None,
                },
                iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
                    Message::Pointer(position)
                }
                iced::Event::Touch(iced::touch::Event::FingerPressed { .. }) => Message::Touch,
                _ => return None,
            }))
        })
    }
    /// Puts the panel in its first state as it opens.
    pub(crate) fn clipboard_panel_opening(&mut self) -> Task<ShellMessage> {
        let preferences = self.desired_settings.clipboard;
        let state = &mut self.clipboard;
        state.entries.expire(preferences.minutes, Instant::now());
        state.query.clear();
        state.menu = false;
        state.offset = 0.0;
        state.hovered = None;
        state.pointer = None;
        state.by_keyboard = false;
        state.by_touch = false;
        state.rows = Rc::new(Rows(state.entries.shown("")));
        let first = state
            .entries
            .latest()
            .or_else(|| state.rows.0.iter().find(|entry| !entry.pinned))
            .or_else(|| state.rows.0.first())
            .map(|entry| entry.id);
        state.origin = None;
        let compositor = self.compositor.clone();
        Task::batch([
            Task::perform(async move { compositor.paste_origin().await }, |origin| {
                message(Message::Origin(origin))
            }),
            self.clipboard_select(first),
        ])
    }
    /// Lets go of what only an open panel needs.
    pub(crate) fn clipboard_panel_closed(&mut self) {
        let state = &mut self.clipboard;
        state.rows = Rc::default();
        state.selected = None;
        state.detail = None;
        state.query.clear();
        state.menu = false;
        state.too_large = false;
    }
    /// Shows the history as it is now; the selection moves to a neighbour when its entry went.
    pub(crate) fn clipboard_panel_refresh(&mut self) -> Task<ShellMessage> {
        if self.clipboard_pane().is_none() {
            return Task::none();
        }
        let state = &mut self.clipboard;
        let at = state
            .rows
            .0
            .iter()
            .position(|entry| Some(entry.id) == state.selected);
        state.rows = Rc::new(Rows(state.entries.shown(&state.query)));
        let rows = &state.rows.0;
        let next = rows
            .iter()
            .find(|entry| Some(entry.id) == state.selected)
            .or_else(|| rows.get(at.unwrap_or_default().min(rows.len().saturating_sub(1))))
            .map(|entry| entry.id);
        let select = self.clipboard_select(next);
        Task::batch([select, self.reflow_plugin()])
    }
    fn clipboard_select(&mut self, id: Option<u64>) -> Task<ShellMessage> {
        let state = &mut self.clipboard;
        state.selected = id;
        let Some(id) = id else {
            state.detail = None;
            return Task::none();
        };
        if state.detail.as_ref().is_some_and(|(of, _)| *of == id) {
            return Task::none();
        }
        state.detail = None;
        let Some(content) = state
            .entries
            .get(id)
            .filter(|entry| entry.content.mime != Mime::Text)
            .map(|entry| Arc::clone(&entry.content))
        else {
            return Task::none();
        };
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || detail(&content))
                    .await
                    .ok()
                    .flatten()
            },
            move |detail| message(Message::Loaded(id, detail)),
        )
    }
    /// Records a copy made while the history was collecting.
    pub(crate) fn clipboard_copied(&mut self, content: Arc<Content>) -> Task<ShellMessage> {
        let minutes = self.desired_settings.clipboard.minutes;
        let now = Instant::now();
        self.clipboard.too_large = false;
        self.clipboard.entries.expire(minutes, now);
        self.clipboard.entries.record(content, now);
        self.clipboard_panel_refresh()
    }
    /// The clipboard holds something the history leaves out.
    pub(crate) fn clipboard_unrecorded(&mut self, too_large: bool) {
        self.clipboard.entries.current = None;
        self.clipboard.too_large = too_large;
    }
    /// Forgets what is too old, and everything unpinned while the history is off; whether
    /// anything went.
    pub(crate) fn clipboard_forget(&mut self) -> bool {
        let preferences = self.desired_settings.clipboard;
        let entries = &mut self.clipboard.entries;
        if preferences.enabled {
            entries.expire(preferences.minutes, Instant::now())
        } else {
            entries.clear()
        }
    }
    /// The entry of `request` is on the clipboard, or could not be put there.
    pub(crate) fn clipboard_restored(
        &mut self,
        request: u64,
        result: &Result<(), String>,
    ) -> Task<ShellMessage> {
        let Some(handover) = self
            .clipboard
            .handover
            .as_mut()
            .filter(|handover| handover.request == request)
        else {
            return Task::none();
        };
        if result.is_err() {
            self.clipboard.handover = None;
            self.clipboard.entries.current = None;
            return self.show_note(Note::CopyFailed);
        }
        handover.ready = true;
        self.clipboard_hand_over()
    }
    fn clipboard_hand_over(&mut self) -> Task<ShellMessage> {
        let Some(handover) = self
            .clipboard
            .handover
            .take_if(|handover| handover.ready && handover.closed)
        else {
            return Task::none();
        };
        if !handover.paste {
            return self.show_note(Note::Copied);
        }
        let Some(origin) = self.clipboard.origin.take() else {
            return self.show_note(Note::NotPasted);
        };
        let compositor = self.compositor.clone();
        Task::perform(paste(compositor, origin, handover.mime), |note| {
            note.map_or(ShellMessage::RegionInterior, |note| {
                message(Message::Done(note))
            })
        })
    }
    fn clipboard_take(&mut self, id: u64, paste: bool) -> Task<ShellMessage> {
        let Some(window) = self.clipboard_pane().map(|pane| pane.window) else {
            return Task::none();
        };
        let Some(content) = self
            .clipboard
            .entries
            .get(id)
            .map(|entry| Arc::clone(&entry.content))
        else {
            return Task::none();
        };
        let mime = content.mime;
        let Some(request) = self.clipboard_put_back(content) else {
            return self.show_note(Note::CopyFailed);
        };
        self.clipboard.entries.current = Some(id);
        self.clipboard.handover = Some(Handover {
            request,
            paste,
            mime,
            ready: false,
            closed: false,
        });
        self.queue_panel_action(window, message(Message::Closed(request)))
    }
    fn clipboard_key(&mut self, key: &Key, modifiers: Modifiers) -> Task<ShellMessage> {
        if self.clipboard.menu {
            return Task::none();
        }
        let step = match key {
            Key::Named(Named::ArrowDown) => 1,
            Key::Named(Named::ArrowUp) => -1,
            Key::Named(Named::Enter) => {
                return self
                    .clipboard
                    .selected
                    .map_or_else(Task::none, |id| self.clipboard_take(id, !modifiers.shift()));
            }
            Key::Named(Named::Delete) if self.clipboard.query.is_empty() => {
                return self.clipboard_panel_apply(Message::Remove);
            }
            _ => return Task::none(),
        };
        let state = &mut self.clipboard;
        state.by_keyboard = true;
        state.aim = state.aim.wrapping_add(1);
        let rows = &state.rows.0;
        let Some(last) = rows.len().checked_sub(1) else {
            return Task::none();
        };
        let next = rows
            .iter()
            .position(|entry| Some(entry.id) == state.selected)
            .map_or(0, |at| at.saturating_add_signed(step).min(last));
        let id = rows[next].id;
        let select = self.clipboard_select(Some(id));
        Task::batch([select, self.clipboard_reveal(next)])
    }
    fn clipboard_reveal(&mut self, index: usize) -> Task<ShellMessage> {
        let row = view::row_height();
        let top = index as f32 * row;
        let state = &mut self.clipboard;
        let height = state.height.get();
        let offset = state.offset.max(top + row - height).min(top);
        if (offset - state.offset).abs() < 0.5 {
            return Task::none();
        }
        state.offset = offset;
        iced::widget::operation::scroll_to(
            view::LIST,
            iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: offset },
            iced::widget::operation::Animation::Instant,
        )
    }
    /// Selects the row under the pointer, but not the rows it crosses on its way to the preview.
    fn clipboard_hover(&mut self) -> Task<ShellMessage> {
        let state = &mut self.clipboard;
        let Some(id) = state
            .hovered
            .filter(|id| Some(*id) != state.selected && !state.by_keyboard && !state.menu)
        else {
            self.quiet = true;
            return Task::none();
        };
        state.aim = state.aim.wrapping_add(1);
        if !state.aiming {
            return self.clipboard_select(Some(id));
        }
        let aim = state.aim;
        self.quiet = true;
        Task::perform(tokio::time::sleep(AIM), move |()| {
            message(Message::Aimed(aim))
        })
    }
    pub(crate) fn clipboard_panel_message(&mut self, event: Message) -> Task<ShellMessage> {
        match event {
            Message::Closed(request) => {
                if let Some(handover) = self
                    .clipboard
                    .handover
                    .as_mut()
                    .filter(|handover| handover.request == request)
                {
                    handover.closed = true;
                }
                return self.clipboard_hand_over();
            }
            Message::Done(note) => return self.show_note(note),
            Message::Origin(origin) => {
                self.clipboard.origin = origin;
                self.quiet = true;
                return Task::none();
            }
            _ if self.clipboard_pane().is_none_or(|pane| !pane.visible) => {
                self.quiet = true;
                return Task::none();
            }
            _ => {}
        }
        self.clipboard_panel_apply(event)
    }
    fn clipboard_panel_apply(&mut self, event: Message) -> Task<ShellMessage> {
        let state = &mut self.clipboard;
        match event {
            Message::Closed(_) | Message::Done(_) | Message::Origin(_) => Task::none(),
            Message::Query(query) => {
                state.query = query.chars().take(128).collect();
                state.rows = Rc::new(Rows(state.entries.shown(&state.query)));
                let first = state.rows.0.first().map(|entry| entry.id);
                state.by_keyboard = true;
                let select = self.clipboard_select(first);
                Task::batch([select, self.clipboard_reveal(0)])
            }
            Message::Key(key, modifiers) => self.clipboard_key(&key, modifiers),
            Message::Pointer(position) => {
                let moved = state
                    .pointer
                    .replace(position)
                    .map_or(iced::Vector::ZERO, |last| position - last);
                state.aiming = moved.x > 0.0 && moved.x >= 0.4 * moved.y.abs();
                state.by_keyboard = false;
                state.by_touch = false;
                self.clipboard_hover()
            }
            Message::Touch => {
                state.by_touch = true;
                self.quiet = true;
                Task::none()
            }
            Message::Enter(id) => {
                state.hovered = Some(id);
                self.clipboard_hover()
            }
            Message::Leave(id) => {
                if state.hovered == Some(id) {
                    state.hovered = None;
                    state.aim = state.aim.wrapping_add(1);
                }
                self.quiet = true;
                Task::none()
            }
            Message::Aimed(aim) => {
                if aim == state.aim && !state.by_keyboard {
                    let hovered = state.hovered;
                    self.clipboard_select(hovered)
                } else {
                    self.quiet = true;
                    Task::none()
                }
            }
            // Touch has no hover, so the first tap shows an entry and the next one pastes it.
            Message::Press(id) if state.by_touch && state.selected != Some(id) => {
                self.clipboard_select(Some(id))
            }
            Message::Press(id) => self.clipboard_take(id, true),
            Message::Paste | Message::Copy => match state.selected {
                Some(id) => self.clipboard_take(id, matches!(event, Message::Paste)),
                None => Task::none(),
            },
            Message::Pin => {
                let Some((id, pinned)) = state.selected().map(|entry| (entry.id, entry.pinned))
                else {
                    return Task::none();
                };
                if !state.entries.pin(id, !pinned) {
                    return self.show_note(Note::PinsFull);
                }
                let refresh = self.clipboard_panel_refresh();
                let row = self
                    .clipboard
                    .rows
                    .0
                    .iter()
                    .position(|entry| entry.id == id);
                Task::batch([refresh, self.clipboard_reveal(row.unwrap_or_default())])
            }
            Message::Remove => {
                if let Some(id) = state.selected {
                    state.entries.remove(id);
                }
                self.clipboard_panel_refresh()
            }
            Message::Menu(open) => {
                state.menu = open;
                Task::none()
            }
            Message::Pause(paused) => {
                state.paused = paused;
                state.menu = false;
                self.clipboard_native_sync()
            }
            Message::Clear => {
                state.menu = false;
                state.entries.clear();
                self.clipboard_panel_refresh()
            }
            Message::Settings => {
                state.menu = false;
                match self.clipboard_pane().map(|pane| pane.window) {
                    Some(window) => {
                        self.queue_panel_action(window, ShellMessage::SettingsPage("clipboard"))
                    }
                    None => Task::none(),
                }
            }
            Message::Scrolled(offset) => {
                state.offset = offset;
                Task::none()
            }
            Message::Loaded(id, detail) => {
                if state.selected == Some(id) {
                    state.detail = detail.map(|detail| (id, detail));
                } else {
                    self.quiet = true;
                }
                Task::none()
            }
        }
    }
}

fn detail(content: &Content) -> Option<Detail> {
    match content.mime {
        Mime::Text => None,
        Mime::Png => content.picture(PICTURE_SIDE).map(Detail::Picture),
        Mime::Files => Some(Detail::Files(
            content
                .paths()
                .iter()
                .take(view::FILES)
                .map(|path| {
                    let name = path.file_name().unwrap_or(path.as_os_str());
                    (name.to_string_lossy().into_owned(), path.is_dir())
                })
                .collect(),
        )),
    }
}

/// Presses the paste shortcut in `origin`. `None` when it was
/// pressed, else what to tell the person.
async fn paste(compositor: Compositor, origin: WindowTarget, mime: Mime) -> Option<Note> {
    let Some(class) = compositor.return_to(&origin).await else {
        return Some(Note::NotPasted);
    };
    let pasted = tokio::task::spawn_blocking(move || {
        let terminal = enzimos_shell::default_apps::is_terminal(&class);
        // These paste the selected text, not the clipboard, and have no shortcut for it.
        let bare = ["xterm", "urxvt", "rxvt"]
            .iter()
            .any(|name| class.eq_ignore_ascii_case(name));
        if bare || (terminal && mime != Mime::Text) || enzimos_shell::session_lock::locking() {
            return false;
        }
        enzimos_shell::virtual_keyboard::paste(terminal).is_ok()
    })
    .await
    .unwrap_or(false);
    (!pasted).then_some(Note::NotPasted)
}

/// How the bar draws the copy on the clipboard; text needs no picture beside the icon.
pub(crate) fn bar_visual(entry: &Entry) -> Option<enzimos_shell::plugins::view::Visual> {
    match entry.look {
        Look::Image | Look::Files => crate::plugin_clipboard::visual(&entry.content),
        _ => None,
    }
}
