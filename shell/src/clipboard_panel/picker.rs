//! The latest copies in a small list at the pointer, after a middle click in a text field.
//! The compositor asks before the field gets the selected text; that text is the first row.

use super::{Handover, view};
use crate::{Message as ShellMessage, Shell, window_settings};
use enzimos_shell::{
    clipboard::{
        content::{self, Content, Mime},
        entries::{Entries, Entry},
    },
    i18n::tr,
    search::WindowTarget,
    session_lock,
};
use iced::{
    Element, Length, Point, Subscription, Task,
    keyboard::{Key, key::Named},
    widget::{column, container, mouse_area},
    window,
};
use std::{process::Stdio, sync::Arc, time::Duration, time::Instant};
use tokio::io::AsyncReadExt as _;

const CLASS: &str = "dev.enzim.ClipboardPicker";
const WIDTH: f32 = 330.0;
const INSET: f32 = 7.0;
const RADIUS: f32 = 18.0;
const ROWS: usize = 9;
const PINNED: usize = 4;
/// Pointer travel that counts as moving, not as the shake of a click.
const SHAKE: f32 = 4.0;

struct Row {
    /// Missing when the selected text must not be shown.
    entry: Option<Entry>,
    /// The text selected on the desktop, not a copy.
    selection: bool,
}

/// What happens once the list has closed and the field has the keyboard again.
enum Outcome {
    Selection,
    Entry(u64),
}

#[derive(Default)]
pub(crate) struct Picker {
    /// Whether the compositor was told to ask.
    asks: bool,
    cycle: u64,
    click: u32,
    window: Option<window::Id>,
    origin: Option<WindowTarget>,
    rows: Vec<Row>,
    selected: usize,
    first_pointer: Option<Point>,
    moved: bool,
    middle: bool,
    outcome: Option<Outcome>,
}
impl Picker {
    pub(crate) fn owns(&self, id: window::Id) -> bool {
        self.window == Some(id)
    }
    fn reset(&mut self) -> Option<window::Id> {
        let window = self.window;
        *self = Self {
            asks: self.asks,
            cycle: self.cycle.wrapping_add(1),
            ..Self::default()
        };
        window
    }
}

#[derive(Clone)]
pub(crate) enum Selected {
    Nothing,
    Private,
    Text(Arc<Content>),
}

#[derive(Clone)]
pub(crate) enum Message {
    /// A middle click asked for text at this place.
    Asked(u32),
    Ready(u64, Option<(WindowTarget, Selected)>),
    Placed(u64, bool),
    Key(Key),
    Pointer(Point),
    Middle(bool),
    Enter(usize),
    Choose(usize),
}
impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ClipboardPickerMessage")
    }
}
fn message(value: Message) -> ShellMessage {
    ShellMessage::ClipboardPicker(value)
}

impl Shell {
    /// Lets the compositor ask, or stops it, as Settings says.
    pub(crate) fn sync_clipboard_picker(&mut self, reloaded: bool) -> Task<ShellMessage> {
        let preferences = self.desired_settings.clipboard;
        let asks = enzimos_shell::desktop_session::mode().managed()
            && preferences.enabled
            && preferences.middle_click;
        let picker = &mut self.clipboard.picker;
        if std::mem::replace(&mut picker.asks, asks) == asks && !(reloaded && asks) {
            return Task::none();
        }
        let compositor = self.compositor.clone();
        Task::future(async move {
            if let Err(error) = compositor.ask_before_middle_click(asks).await {
                eprintln!("enzimos-shell: middle click: {error}");
            }
        })
        .discard()
    }
    pub(crate) fn clipboard_picker_subscription(&self) -> Subscription<ShellMessage> {
        if self.clipboard.picker.window.is_none() {
            return Subscription::none();
        }
        iced::event::listen_with(|event, _, _| {
            use iced::mouse::{Button, Event as Mouse};
            Some(message(match event {
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key, .. }) => {
                    Message::Key(key)
                }
                iced::Event::Mouse(Mouse::CursorMoved { position }) => Message::Pointer(position),
                iced::Event::Mouse(Mouse::ButtonPressed(Button::Middle)) => Message::Middle(true),
                iced::Event::Mouse(Mouse::ButtonReleased(Button::Middle)) => Message::Middle(false),
                _ => return None,
            }))
        })
    }
    fn clipboard_picker_asked(&mut self, click: u32) -> Task<ShellMessage> {
        let preferences = self.desired_settings.clipboard;
        self.clipboard
            .entries
            .expire(preferences.minutes, Instant::now());
        let opens = preferences.enabled
            && preferences.middle_click
            && !self.clipboard.entries.is_empty()
            && !session_lock::locking();
        let close = self.close_clipboard_picker();
        let picker = &mut self.clipboard.picker;
        picker.click = click;
        let cycle = picker.cycle;
        let compositor = self.compositor.clone();
        let read = Task::perform(
            async move {
                let origin = if opens {
                    compositor.typing_window().await
                } else {
                    None
                };
                let Some(origin) = origin else {
                    compositor.answer_middle_click(click, false).await;
                    return None;
                };
                // The field has pasted already when the answer came too late.
                if !compositor.answer_middle_click(click, true).await {
                    return None;
                }
                Some((origin, selected_text().await))
            },
            move |ready| message(Message::Ready(cycle, ready)),
        );
        Task::batch([close, read])
    }
    fn clipboard_picker_ready(
        &mut self,
        origin: WindowTarget,
        selected: Selected,
    ) -> Task<ShellMessage> {
        let entries = self.clipboard.entries.shown("");
        let picker = &mut self.clipboard.picker;
        picker.rows = rows(selected, entries);
        let target = origin.clone();
        picker.origin = Some(origin);
        let height = height(picker.rows.len());
        let cycle = picker.cycle;
        let compositor = self.compositor.clone();
        let (metrics, bar) = (self.metrics, self.bar);
        Task::perform(
            async move {
                let typing = compositor.type_past_list(&target).await;
                typing.is_ok()
                    && compositor
                        .prepare_overlay(CLASS, WIDTH, height, true, metrics, bar)
                        .await
                        .is_ok()
            },
            move |placed| message(Message::Placed(cycle, placed)),
        )
    }
    pub(crate) fn clipboard_picker_message(&mut self, event: Message) -> Task<ShellMessage> {
        let picker = &mut self.clipboard.picker;
        match event {
            Message::Asked(click) => self.clipboard_picker_asked(click),
            Message::Ready(cycle, Some((origin, selected))) if cycle == picker.cycle => {
                self.clipboard_picker_ready(origin, selected)
            }
            Message::Placed(cycle, placed) if cycle == picker.cycle && picker.window.is_none() => {
                if !placed {
                    let click = picker.click;
                    picker.reset();
                    let compositor = self.compositor.clone();
                    return Task::future(async move {
                        compositor.answer_middle_click(click, false).await;
                    })
                    .discard();
                }
                let settings = window_settings(CLASS, WIDTH, height(picker.rows.len()));
                let (id, open) = window::open(settings);
                picker.window = Some(id);
                open.map(ShellMessage::Opened)
            }
            _ if picker.window.is_none() || picker.outcome.is_some() => {
                self.quiet = true;
                Task::none()
            }
            Message::Key(key) => self.clipboard_picker_key(&key),
            Message::Pointer(position) => {
                let first = *picker.first_pointer.get_or_insert(position);
                picker.moved |= first.distance(position) > SHAKE;
                self.quiet = true;
                Task::none()
            }
            Message::Enter(index) => {
                if picker.moved && index < picker.rows.len() {
                    picker.selected = index;
                } else {
                    self.quiet = true;
                }
                Task::none()
            }
            Message::Middle(true) => {
                picker.middle = true;
                self.quiet = true;
                Task::none()
            }
            // Without moving, a second middle click pastes the selected text as ever.
            Message::Middle(false) if picker.middle => {
                let index = if picker.moved { picker.selected } else { 0 };
                self.clipboard_picker_choose(index)
            }
            Message::Choose(index) => self.clipboard_picker_choose(index),
            _ => Task::none(),
        }
    }
    fn clipboard_picker_key(&mut self, key: &Key) -> Task<ShellMessage> {
        let picker = &mut self.clipboard.picker;
        let last = picker.rows.len().saturating_sub(1);
        match key {
            Key::Named(Named::ArrowDown) => picker.selected = (picker.selected + 1).min(last),
            Key::Named(Named::ArrowUp) => picker.selected = picker.selected.saturating_sub(1),
            Key::Named(Named::Enter) => {
                let index = picker.selected;
                return self.clipboard_picker_choose(index);
            }
            Key::Named(
                Named::Shift
                | Named::Control
                | Named::Alt
                | Named::AltGraph
                | Named::Super
                | Named::Meta
                | Named::Hyper
                | Named::CapsLock
                | Named::NumLock
                | Named::Fn,
            ) => self.quiet = true,
            // Letters never get here: the compositor hands them to the field.
            _ => return self.close_clipboard_picker(),
        }
        Task::none()
    }
    fn clipboard_picker_choose(&mut self, index: usize) -> Task<ShellMessage> {
        let picker = &self.clipboard.picker;
        let (Some(window), Some(row)) = (picker.window, picker.rows.get(index)) else {
            return Task::none();
        };
        let outcome = match &row.entry {
            _ if row.selection => Outcome::Selection,
            Some(entry) => {
                let (id, content) = (entry.id, Arc::clone(&entry.content));
                let mime = content.mime;
                let Some(request) = self.clipboard_put_back(content) else {
                    let close = self.close_clipboard_picker();
                    return Task::batch([
                        close,
                        self.show_note(crate::shell_osd::Note::CopyFailed),
                    ]);
                };
                self.clipboard.entries.current = Some(id);
                self.clipboard.handover = Some(Handover {
                    request,
                    paste: true,
                    mime,
                    ready: false,
                    closed: false,
                });
                Outcome::Entry(request)
            }
            None => return Task::none(),
        };
        self.clipboard.picker.outcome = Some(outcome);
        window::close(window)
    }
    pub(crate) fn close_clipboard_picker(&mut self) -> Task<ShellMessage> {
        self.clipboard
            .picker
            .reset()
            .map_or_else(Task::none, window::close)
    }
    pub(crate) fn clipboard_picker_window(&mut self, event: &window::Event) -> Task<ShellMessage> {
        let picker = &mut self.clipboard.picker;
        match event {
            window::Event::Closed => {
                let (outcome, origin, click) =
                    (picker.outcome.take(), picker.origin.take(), picker.click);
                picker.reset();
                let (Some(outcome), Some(origin)) = (outcome, origin) else {
                    return Task::none();
                };
                let compositor = self.compositor.clone();
                match outcome {
                    Outcome::Entry(request) => {
                        self.clipboard.origin = Some(origin);
                        self.clipboard_panel_message(super::Message::Closed(request))
                    }
                    Outcome::Selection => Task::future(async move {
                        if compositor.return_to(&origin).await.is_some() {
                            compositor.answer_middle_click(click, false).await;
                        }
                    })
                    .discard(),
                }
            }
            window::Event::Unfocused | window::Event::CloseRequested
                if picker.outcome.is_none() =>
            {
                self.close_clipboard_picker()
            }
            _ => Task::none(),
        }
    }
    pub(crate) fn clipboard_picker_view(
        &self,
        id: window::Id,
    ) -> Option<Element<'_, ShellMessage>> {
        let picker = &self.clipboard.picker;
        if !picker.owns(id) {
            return None;
        }
        let palette = self.window_tokens(Some(id)).palette;
        let text = f32::from(self.metrics.text);
        let rows = picker.rows.iter().enumerate().map(|(index, row)| {
            mouse_area(view::picker_row(
                row.entry.as_ref(),
                row.selection.then(|| tr("shell-clipboard-selected-text")),
                index == picker.selected,
                text,
                palette.surface,
                format!("clipboard-pick-{index}"),
                message(Message::Choose(index)),
            ))
            .on_enter(message(Message::Enter(index)))
            .into()
        });
        let list = container(column(rows))
            .padding(INSET)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                text_color: Some(palette.text),
                ..Default::default()
            });
        Some(self.transient_glass(id, list, RADIUS))
    }
}

fn height(rows: usize) -> f32 {
    let closed = rows.saturating_sub(1) as f32 * view::picker_row_height(false);
    (INSET * 2.0 + closed + view::picker_row_height(true)).ceil()
}

/// The selected text first, then the newest copies, then pinned ones.
fn rows(selected: Selected, entries: Vec<Entry>) -> Vec<Row> {
    let mut rows = Vec::new();
    match selected {
        Selected::Nothing => {}
        Selected::Private => rows.push(Row {
            entry: None,
            selection: true,
        }),
        Selected::Text(content) => {
            let mut one = Entries::default();
            one.record(content, Instant::now());
            rows.push(Row {
                entry: one.latest().cloned(),
                selection: true,
            });
        }
    }
    let shown = rows
        .first()
        .and_then(|row| Some(row.entry.as_ref()?.content.digest));
    let (pinned, mut copies): (Vec<_>, Vec<_>) = entries
        .into_iter()
        .filter(|entry| Some(entry.content.digest) != shown)
        .partition(|entry| entry.pinned);
    let pinned: Vec<_> = pinned.into_iter().take(PINNED).collect();
    copies.truncate(ROWS - rows.len() - pinned.len());
    rows.extend(copies.into_iter().chain(pinned).map(|entry| Row {
        entry: Some(entry),
        selection: false,
    }));
    rows
}

/// The text selected on the desktop, unless its app marks it as a secret.
async fn selected_text() -> Selected {
    let read = async {
        let mimes = paste_primary(&["--list-types"], 64 * 1024).await?;
        let mimes: Vec<String> = String::from_utf8_lossy(&mimes)
            .lines()
            .filter(|mime| !mime.starts_with("image/") && *mime != "text/uri-list")
            .map(str::to_owned)
            .collect();
        let text = |mime: &String| Mime::Text.names().contains(&mime.as_str());
        if !mimes.iter().any(text) {
            return None;
        }
        let Some((Mime::Text, name)) = content::choose(&mimes) else {
            return Some(Selected::Private);
        };
        let bytes = paste_primary(&["--no-newline", "--type", &name], Mime::Text.limit()).await;
        Some(
            bytes
                .and_then(|bytes| Content::decode(Mime::Text, bytes).ok())
                .map_or(Selected::Private, |content| Selected::Text(content.into())),
        )
    };
    match tokio::time::timeout(Duration::from_millis(400), read).await {
        Ok(selected) => selected.unwrap_or(Selected::Nothing),
        Err(_) => Selected::Private,
    }
}
async fn paste_primary(arguments: &[&str], limit: usize) -> Option<Vec<u8>> {
    let mut child = tokio::process::Command::new("wl-paste")
        .arg("--primary")
        .args(arguments)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut bytes = Vec::new();
    let output = child.stdout.take()?;
    output
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    (bytes.len() <= limit && child.wait().await.ok()?.success()).then_some(bytes)
}
