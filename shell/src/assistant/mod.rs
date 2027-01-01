//! Assistant corner button and chat panel backed by the harness client.

use enzimos_shell::{
    agent_accounts,
    agent_harness::{self, ApprovalMode, Screenshots, terminal},
    i18n::tr,
};
mod attachments;
mod button;
mod card;
mod client;
mod history;
mod models;
mod motion;
mod resize;
mod shortcuts;
mod transcript;
mod view;

use crate::{Message as ShellMessage, Shell};
use enzimos_shell::ai_readiness::{Readiness, Usable};
use enzimos_shell::compositor::{
    Dock, PanelLayout, Spot, Surroundings, TriggerLayout, Zone, trigger_layout,
};
use enzimos_shell::settings::{AssistantCorner, AssistantPlace, BarEdge, Change, Metrics};
use enzui_core::{
    context_menu::InvocationKind,
    menu_model::{CheckState, MenuEntryModel, MenuModel},
};
use enzui_widgets::{
    context_menu_host::{ContextMenuEvent, ContextMenuState, apply_event},
    menu_button::MenuButtonEvent,
};
use iced::{Rectangle, Task, widget::text_editor, window};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
pub(crate) use transcript::Transcript;

pub(crate) const TRANSCRIPT: &str = "assistant-transcript";
const SELECTION: &str = "assistant-selection";
pub(crate) const COMPOSER: &str = "assistant-composer";
const MAX_PROMPT_BYTES: usize = 65_536;
const PROMPT_COUNT_THRESHOLD: usize = MAX_PROMPT_BYTES * 9 / 10;

fn prompt_too_long(text: &str) -> bool {
    text.trim().len() > MAX_PROMPT_BYTES
}

#[derive(Clone, Debug)]
pub(crate) struct SessionRow {
    pub id: String,
    pub title: String,
    pub preview: String,
    pub updated: i64,
}

#[derive(Debug, Clone)]
pub(crate) enum Message {
    Service(client::Service),
    CheckReadiness,
    Readiness(ReadinessKey, Readiness),
    RetryDownloads,
    RetryQueued(Result<(), String>),
    Attachments(attachments::Message),
    Resize(resize::Message),
    Models(models::Message),
    Shortcut(shortcuts::Message),
    Regenerate,
    EditLast,
    CancelEdit,
    HistorySearch(String),
    HistoryAction(Option<HistoryAction>),
    ChatTitle(String),
    SaveHistoryAction,
    HistoryActionDone(HistoryAction, Result<Value, String>),
    ModelSettings,
    OpenSettings(&'static str),
    Pin(bool),
    Shortcuts(bool),
    TriggerPlaced(u64, Result<(String, TriggerLayout), String>),
    /// The AI or dictation was turned on or off.
    Usable(Usable),
    Hover(bool),
    /// The pointer is on this part of the button.
    Point(Part),
    /// Opens the panel and starts talking to it.
    Talk,
    /// The button has said long enough that a turn is done.
    DoneSeen(u64),
    /// The button that said this has hidden.
    ButtonHidden(u64),
    /// Tab was pressed in this window.
    Tab(window::Id),
    Corner(enzimos_shell::commands::EdgeContact),
    ShowCornerDue(u64),
    HideDue(u64),
    Toggle,
    /// Asks in a new chat, or adds to the draft when a chat is busy.
    Ask(String),
    PanelPrepared(u64, Result<(String, PanelLayout), String>),
    /// Opens the small card for one question in place of the panel.
    Quick,
    FullHeight(bool),
    Place(AssistantPlace),
    More(MenuButtonEvent),
    Reserved(Option<Reservation>, Result<(), String>),
    /// Next prompts the model offered after the answer of that revision.
    Suggested(String, u64, Vec<(String, String)>, bool),
    Suggestion(String),
    Speak,
    Pick(String),
    Previewed(String, Result<(String, String), String>),
    PanelHeight(window::Id, f32),
    Hidden(window::Id),
    BlurTarget(u64, Option<String>),
    Close,
    Sessions(Result<Vec<SessionRow>, String>),
    Loaded(String, Result<(Value, transcript::Sizes), String>),
    /// A picture of a chat was read: the chat's count, the path and the pixels.
    Pictured(u64, String, transcript::Picture),
    Created(String, Result<client::Opened, String>),
    ModelResident(u64, Option<bool>),
    Turn(u64, client::TurnEvent),
    Answered(String, Result<Value, String>),
    Steered(String, Result<Value, String>),
    Edit(text_editor::Action),
    Send,
    Stop,
    NewChat,
    History(bool),
    ShowRequest,
    Open(String),
    Toggled(String),
    ToggledCall(String, usize),
    Decide(String, bool, bool),
    ShowApprovals(bool),
    ChooseApproval(ApprovalMode),
    ConfirmApproval(ApprovalMode),
    Terminal(terminal::Action),
    TerminalChanged,
    TerminalRead(terminal::Snapshot),
    DefaultRead(u64, ApprovalMode),
    TerminalSaved(Result<(), String>),
    ApprovalChanged(Result<(), String>, ApprovalMode),
    ChooseScreenshots(Screenshots),
    AllowDesktopControl,
    DesktopControlFinished(String, Result<(), String>),
    ScreenshotsChanged(Result<Value, String>, Screenshots),
    Link(String),
    OpenCard(card::Open),
    OpenCardWith(card::Open, Option<String>),
    LinkFailed(Option<String>),
    Copy(String),
    OpenSelectionMenu(InvocationKind, String),
    SelectionMenu(ContextMenuEvent),
    Retry,
    Measured(String, enzui_widgets::row_measure::RowMeasurement),
    Scrolled(iced::widget::scrollable::Viewport),
    Latest,
    Tick,
    Placed(Result<(), String>),
    /// The tab's window reached its corner (or failed to).
    TriggerMoved(window::Id, Result<bool, String>),
}

pub(crate) fn message(message: Message) -> ShellMessage {
    ShellMessage::Assistant(message)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Placement {
    enabled: bool,
    floats: bool,
    corner: AssistantCorner,
    metrics: Metrics,
    bar: BarEdge,
    sides: (u32, u32),
    /// The resting button, when a dock moves it out of its corner.
    beside_dock: Option<Rectangle>,
    talk: bool,
}

/// The room the windows leave for the full-height panel.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Reservation {
    output: String,
    right: bool,
    width: f32,
}

/// A part of the resting corner button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Ask,
    Talk,
}

/// What the corner button says; `None` hides it.
#[derive(Clone, Debug, PartialEq)]
enum Notice {
    /// The star and the microphone, with a word for the one pointed at.
    Rest(Option<Part>),
    Working { step: String },
    Waiting { request: String },
    Done { title: Option<String> },
    Failed,
}

impl Default for Notice {
    fn default() -> Self {
        Self::Rest(None)
    }
}

/// How the last turn ended, until the button has said so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Done,
    Failed,
}

/// How long the button says that a turn is done.
const DONE_SHOWN: Duration = Duration::from_secs(4);
/// Longer than the button takes to hide.
const HIDDEN_AFTER: Duration = Duration::from_millis(500);
/// How long an opening panel may take before the microphone stays off.
const TALK_WAITS: Duration = Duration::from_secs(5);

/// The last question and answer of a chat picked in the Ask bar's history.
struct Preview {
    id: String,
    /// `None` while the chat is read.
    text: Option<Result<(String, String), String>>,
    /// Stops the reading when another chat is picked or the preview closes.
    _reading: iced::task::Handle,
}

pub(crate) struct Trigger {
    pub window: window::Id,
    pub layout: TriggerLayout,
    /// The button stays transparent until the compositor positions it.
    pub placed: bool,
}

pub(crate) struct Pane {
    pub window: window::Id,
    pub output: String,
    pub layout: PanelLayout,
    drawn_height: Option<f32>,
    pub spot: Spot,
    /// The compositor holds the window at its place.
    pub placed: bool,
    pub visible: bool,
    pub started: bool,
}

#[derive(Debug, Clone)]
pub(crate) enum HistoryAction {
    Rename { id: String, title: String },
    Delete { id: String, title: String },
}

struct EditLast {
    draft: text_editor::Content,
}

#[derive(Clone, Copy)]
enum TurnRequest {
    New,
    Revise(u64),
    RetryInterrupted,
}

pub(crate) struct Running {
    pub serial: u64,
    pub since: Instant,
    pub loading_model: bool,
    checking_model: bool,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    previous: Option<Transcript>,
    request: TurnRequest,
    prompt: String,
    started: bool,
    completed: Option<u64>,
}

struct MoreMenu {
    model: MenuModel,
    state: enzui_core::menu_model::MenuState,
}

impl Default for MoreMenu {
    fn default() -> Self {
        Self {
            model: MenuModel::new(vec![MenuEntryModel::command(
                "settings",
                tr("shell-assistant-settings-open"),
            )]),
            state: enzui_core::menu_model::MenuState::closed(),
        }
    }
}

struct SelectionMenu {
    model: MenuModel,
    state: ContextMenuState,
    text: String,
}

impl SelectionMenu {
    fn new(at: InvocationKind, text: String) -> Self {
        let mut state = ContextMenuState::closed();
        state.open(at);
        Self {
            model: MenuModel::new(vec![
                MenuEntryModel::command("copy", tr("shell-copy")).icon("copy"),
            ]),
            state,
            text,
        }
    }

    fn update(&mut self, event: ContextMenuEvent) -> Option<String> {
        apply_event(&mut self.model, &mut self.state, &event)
            .filter(|id| id.as_str() == "copy")
            .map(|_| std::mem::take(&mut self.text))
    }
}

#[derive(Default)]
pub(crate) struct State {
    placement: Option<Placement>,
    /// Counts placements. A later step of an earlier one checks it and stops.
    placement_serial: Arc<AtomicU64>,
    retry: Option<Instant>,
    pub trigger: Option<Trigger>,
    /// An AI is set up; without one the Assistant is off.
    pub ai: bool,
    /// Dictation is on.
    dictation: bool,
    /// The person wants the Assistant, whether or not it has an AI.
    pub wanted: bool,
    /// The button shows (pointer at the corner or over it).
    pub shown: bool,
    hover: bool,
    corner_hover: bool,
    /// The keyboard is on the button.
    focused: bool,
    pointed: Option<Part>,
    /// How the last turn ended while the panel was closed.
    outcome: Option<Outcome>,
    outcome_serial: u64,
    /// What the button shows, or showed before it hid.
    said: Notice,
    leaving: bool,
    said_serial: u64,
    /// The microphone starts once the panel can take the words.
    talk: Option<Instant>,
    /// The wider corner zone of a hidden button is armed.
    wide_zone: bool,
    corner_serial: u64,
    hide_serial: u64,
    /// A window lies over the resting button.
    covered: bool,
    /// The panel is the small card for one question.
    quick: bool,
    /// The panel opens again once it has closed, in its new place.
    reopen: bool,
    reserved: Option<Reservation>,
    reserving: bool,
    more: MoreMenu,
    preview: Option<Preview>,
    pub panel: Option<Pane>,
    panel_serial: u64,
    focus_serial: u64,
    panel_opening: bool,
    drag: Option<resize::Drag>,
    model_picker: models::State,
    pub service: Option<Result<(), String>>,
    /// On-device AI setup as last read, and the chat it was read for.
    readiness: Option<(ReadinessKey, Readiness)>,
    readiness_checking: Option<ReadinessKey>,
    /// Try again was pressed and its downloads are not queued yet: the old
    /// record still says Failed meanwhile.
    retrying: bool,
    /// The provider the open session talks to, once the service has said.
    session_provider: Option<String>,
    /// The model the service answers with, for the composer.
    pub model: String,
    pub sessions: Vec<SessionRow>,
    local_model: Option<String>,
    pub session: Option<String>,
    pub approval_mode: ApprovalMode,
    pub screenshots: Screenshots,
    pub choosing_approval: bool,
    pending_mode: Option<ApprovalMode>,
    default_revision: u64,
    terminal: terminal::Control,
    terminal_busy: bool,
    terminal_error: Option<String>,
    pub approval_busy: bool,
    pub desktop_control_pending: bool,
    pub title: String,
    pub transcript: Transcript,
    selection_menu: Option<SelectionMenu>,
    pub composer: text_editor::Content,
    drafts: HashMap<Option<String>, (text_editor::Content, Vec<attachments::Attachment>)>,
    files: Vec<attachments::Attachment>,
    last_files: Vec<attachments::Attachment>,
    attachment_loader: attachments::State,
    revision: Option<EditLast>,
    completed: Option<u64>,
    history_search: String,
    history_action: Option<HistoryAction>,
    shortcuts: bool,
    shortcut_editor: shortcuts::State,
    steering: bool,
    pub export_failed: bool,
    /// A saved chat was opened and its text has not arrived.
    pub fetching: bool,
    interrupted: bool,
    pub running: Option<Running>,
    turn_serial: u64,
    pub history: bool,
    loaded: bool,
    pub error: Option<String>,
    pub scroll: f32,
    pub viewport: f32,
    pub away: bool,
    /// The chat and picture being read.
    reading: Option<(u64, String)>,
    pub now: Option<Instant>,
}

impl State {
    pub(crate) fn new(usable: Usable) -> Self {
        Self {
            ai: usable.ai,
            dictation: usable.dictation,
            ..Self::default()
        }
    }
    fn fetch(&mut self, id: String) -> Task<ShellMessage> {
        self.approval_busy = true;
        self.fetching = true;
        export(id)
    }

    /// Reads the open chat's next picture, one at a time and those on screen first.
    fn read_picture(&mut self) -> Task<ShellMessage> {
        if self.panel.is_none() {
            return Task::none();
        }
        let top = if self.away {
            self.scroll
        } else {
            self.transcript.geometry().total_height() - self.viewport
        };
        let Some(next) = self.transcript.next_picture(top, top + self.viewport) else {
            return Task::none();
        };
        // A read for a chat that is gone does not hold back this one.
        if self
            .reading
            .as_ref()
            .is_some_and(|(chat, _)| *chat == next.0)
        {
            return Task::none();
        }
        self.reading = Some(next.clone());
        let (chat, path) = next;
        perform(async move {
            let file = path.clone();
            let picture = tokio::task::spawn_blocking(move || transcript::decode(&file))
                .await
                .unwrap_or(transcript::Picture {
                    size: None,
                    pixels: transcript::Pixels::Missing,
                });
            Message::Pictured(chat, path, picture)
        })
    }

    fn dismiss_after_blur(&self, serial: u64, class: Option<&str>) -> bool {
        serial == self.focus_serial
            && !matches!(
                class,
                Some(
                    "dev.enzim.AgentConsent"
                        | "dev.enzim.PortalAccess"
                        | "dev.enzim.AssistantPanel"
                )
            )
    }

    /// The setup a chat with the local model waits for, if any.
    pub(crate) fn waiting_for_ai(&self) -> Option<&Readiness> {
        let key = self.readiness_key();
        if key.1.as_deref().is_some_and(|provider| provider != "local") {
            return None;
        }
        self.readiness
            .as_ref()
            .filter(|(read_for, readiness)| *read_for == key && *readiness != Readiness::Ready)
            .map(|(_, readiness)| readiness)
    }

    /// Whether the composer waits: for setup under way, or, for a chat that
    /// may use the local model, until its first reading when the last one did
    /// not find the AI ready.
    pub(crate) fn composer_waiting(&self) -> bool {
        if self.waiting_for_ai().is_some() {
            return true;
        }
        let key = self.readiness_key();
        let online = key.1.as_deref().is_some_and(|provider| provider != "local");
        !online
            && self.readiness.as_ref().is_none_or(|(read_for, readiness)| {
                *read_for != key && *readiness != Readiness::Ready
            })
    }

    /// The chat the composer sends to, and its provider when known: the open
    /// session's own, else the picker's choice for a new chat or the one in
    /// Settings. None leaves the harness default.
    fn readiness_key(&self) -> ReadinessKey {
        let provider = if self.session.is_some() {
            self.session_provider.clone()
        } else {
            self.model_picker.known_provider()
        };
        (self.session.clone(), provider)
    }

    /// Whether a menu that can reach past the panel is open.
    fn menu_open(&self) -> bool {
        self.choosing_approval
            || self.more.state.is_open()
            || self.model_picker.open
            || self.model_picker.effort_open
            || self
                .selection_menu
                .as_ref()
                .is_some_and(|menu| menu.state.is_open())
    }

    fn close_permissions(&mut self) {
        self.default_revision = self.default_revision.wrapping_add(1);
        self.choosing_approval = false;
        self.pending_mode = None;
        self.terminal.dismiss();
        self.terminal_error = None;
    }

    fn confirming(&self) -> bool {
        self.pending_mode.is_some() || (self.terminal.confirming() && self.agent().is_none())
    }

    /// The agent program that answers this chat. It has its own command line,
    /// so the terminal switch is not for it.
    fn agent(&self) -> Option<String> {
        Some(self.current_choice().provider)
            .filter(|provider| agent_accounts::name(provider).is_some())
    }

    /// Each agent program gives a level its own meaning, so one granted to
    /// another model does not carry over.
    fn agent_changed(&mut self, before: Option<&str>) {
        if self.session.is_none()
            && self.approval_mode != ApprovalMode::Ask
            && self.agent().as_deref() != before
        {
            self.approval_mode = ApprovalMode::Ask;
            self.close_permissions();
        }
    }

    fn terminal_blocked(&self) -> Option<&str> {
        self.terminal
            .blocked()
            .or_else(|| self.terminal_unavailable())
    }

    fn terminal_unavailable(&self) -> Option<&str> {
        match &self.service {
            Some(Err(error)) => return Some(error),
            None => return Some(tr("shell-reading")),
            Some(Ok(())) => {}
        }
        let choice = self.current_choice();
        // These are the harness's built-in local profiles. Custom local models
        // use the ordinary tool catalogue.
        (choice.provider == "local"
            && matches!(
                choice.model.as_str(),
                "" | "local" | "minicpm5-1b" | "lfm3-vl-2b" | "qwen3.5-0.8b"
            ))
        .then(|| tr("shell-agent-terminal-model"))
    }

    fn new_approval(&mut self, preferred: ApprovalMode) {
        self.close_permissions();
        self.screenshots = Screenshots::Off;
        // A saved default is a preference, never a grant for the next chat.
        self.approval_mode = ApprovalMode::Ask;
        self.choosing_approval = self.request_mode(preferred);
    }

    fn request_mode(&mut self, mode: ApprovalMode) -> bool {
        let prompt = match mode {
            ApprovalMode::Ask => false,
            ApprovalMode::WorkspaceEdits => self.approval_mode == ApprovalMode::Ask,
            ApprovalMode::AllowAll => self.approval_mode != ApprovalMode::AllowAll,
        };
        self.pending_mode = prompt.then_some(mode);
        prompt
    }

    fn switch_draft(&mut self, next: Option<String>) {
        self.cancel_edit();
        self.attachment_loader.cancel();
        let (composer, files) = self.drafts.remove(&next).unwrap_or_default();
        let previous = std::mem::replace(&mut self.composer, composer);
        let previous_files = std::mem::replace(&mut self.files, files);
        if !previous.text().trim().is_empty() || !previous_files.is_empty() {
            self.drafts
                .insert(self.session.clone(), (previous, previous_files));
        }
        self.completed = None;
        self.interrupted = false;
        self.last_files.clear();
        self.selection_menu = None;
        self.transcript.suggest(Vec::new());
        self.session = next;
        self.local_model = None;
        self.session_provider = None;
        self.model_picker.session_level = None;
    }

    fn cancel_edit(&mut self) {
        if let Some(edit) = self.revision.take() {
            self.composer = edit.draft;
        }
    }

    fn clear_sent_draft(&mut self, prompt: &str) {
        if self.composer.text().trim() == prompt {
            self.composer = text_editor::Content::new();
        }
    }

    /// The chats the history search finds, newest first.
    fn matching_sessions(&self) -> impl Iterator<Item = &SessionRow> + Clone {
        let query = self.history_search.trim().to_lowercase();
        self.sessions.iter().filter(move |row| {
            query.is_empty()
                || row.title.to_lowercase().contains(&query)
                || row.preview.to_lowercase().contains(&query)
        })
    }

    fn attachments_available(&self) -> bool {
        self.files.len() < attachments::MAX_FILES
            && self.running.is_none()
            && !self.approval_busy
            && !self.attachment_loader.busy()
            && self.revision.is_none()
            && !self.history
            && !self.shortcuts
            && !self.quick
    }

    fn revision_allowed(&self) -> bool {
        self.completed.is_some()
            && self.session.is_some()
            && self.running.is_none()
            && !self.approval_busy
            && !self.steering
            && !self.confirming()
            && !self.export_failed
            && !self.attachment_loader.busy()
    }

    fn can_revise(&self) -> bool {
        self.revision.is_none() && self.revision_allowed()
    }

    pub(crate) fn owns(&self, id: window::Id) -> bool {
        self.trigger
            .as_ref()
            .is_some_and(|trigger| trigger.window == id)
            || self.owns_panel(id)
    }
    pub(crate) fn owns_panel(&self, id: window::Id) -> bool {
        self.panel.as_ref().is_some_and(|pane| pane.window == id)
    }
    /// The pointer or the keyboard keeps the button shown.
    fn held(&self) -> bool {
        self.hover || self.corner_hover || self.focused
    }

    pub(crate) fn owns_trigger(&self, id: window::Id) -> bool {
        self.trigger
            .as_ref()
            .is_some_and(|trigger| trigger.window == id)
    }
}

fn perform(
    future: impl std::future::Future<Output = Message> + Send + 'static,
) -> Task<ShellMessage> {
    Task::perform(future, message)
}

fn revoke_desktop_control(session: Option<String>) -> Task<ShellMessage> {
    let Some(session) = session else {
        return Task::none();
    };
    Task::future(async move {
        use enzimos_shell::desktop_control::{Request, request};
        let _ = request(&session, Request::Revoke).await;
    })
    .discard()
}

fn rows(value: &Value) -> Vec<SessionRow> {
    let mut rows: Vec<_> = value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            Some(SessionRow {
                id: row["id"].as_str()?.to_owned(),
                title: row["title"]
                    .as_str()
                    .filter(|title| !title.trim().is_empty())
                    .unwrap_or_else(|| tr("shell-chat"))
                    .to_owned(),
                preview: row["preview"].as_str().unwrap_or("").to_owned(),
                updated: row["updated"].as_i64().unwrap_or(0),
            })
        })
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.updated));
    rows
}

fn list() -> Task<ShellMessage> {
    perform(async {
        Message::Sessions(
            client::request("session.list", json!({}))
                .await
                .map(|value| rows(&value)),
        )
    })
}

/// Session and provider a readiness result was read for.
type ReadinessKey = (Option<String>, Option<String>);

/// Reads whether on-device AI is still being set up. Only chats that use the
/// local model wait for it: the given provider, else the harness default.
fn readiness(key: ReadinessKey) -> Task<ShellMessage> {
    perform(async move {
        let provider = key.1.clone();
        let ready = tokio::task::spawn_blocking(move || {
            let local = provider.map_or_else(
                || {
                    enzimos_shell::agent_harness::load()
                        .ok()
                        .flatten()
                        .is_none_or(|config| {
                            enzimos_shell::agent_harness::summary(&config).provider == "local"
                        })
                },
                |provider| provider == "local",
            );
            if local {
                enzimos_shell::ai_readiness::read()
            } else {
                Readiness::Ready
            }
        })
        .await
        .unwrap_or(Readiness::Ready);
        Message::Readiness(key, ready)
    })
}

fn warmup(session: Option<String>) -> Task<ShellMessage> {
    Task::future(client::warmup(session)).discard()
}

fn model_residency(serial: u64, model: String, delay: Duration) -> Task<ShellMessage> {
    perform(async move {
        tokio::time::sleep(delay).await;
        let resident = tokio::task::spawn_blocking(move || {
            enzimos_shell::local_ai::text_model_resident(&model)
        })
        .await
        .ok()
        .flatten();
        Message::ModelResident(serial, resident)
    })
}

fn export(id: String) -> Task<ShellMessage> {
    perform(async move {
        let result = async {
            let resumed = client::request("session.resume", json!({"session_id": id})).await?;
            let mut exported = client::request(
                "session.export",
                json!({"session_id": id, "items_only": true}),
            )
            .await?;
            exported["approval_mode"] = resumed["approval_mode"].clone();
            exported["screenshots"] = resumed["screenshots"].clone();
            Ok(exported)
        }
        .await;
        let result = match result {
            Ok(chat) => tokio::task::spawn_blocking(move || {
                let sizes = transcript::sizes(chat["items"].as_array().map_or(&[], Vec::as_slice));
                (chat, sizes)
            })
            .await
            .map_err(|error| error.to_string()),
            Err(error) => Err(error),
        };
        Message::Loaded(id, result)
    })
}

/// Reads a saved chat for the Ask bar's history.
fn preview(id: String) -> Task<ShellMessage> {
    perform(async move {
        let result = client::request(
            "session.export",
            json!({"session_id": id, "items_only": true}),
        )
        .await
        .map(|chat| transcript::last_exchange(chat["items"].as_array().map_or(&[], Vec::as_slice)));
        Message::Previewed(id, result)
    })
}

/// Asks the model for next prompts and a name for a chat that has none. An older
/// service, a busy one or one whose model cannot answer cheaply gives neither.
fn suggest(session: String, revision: u64) -> Task<ShellMessage> {
    perform(async move {
        let value = client::request(
            "turn.suggest",
            json!({"session_id": session, "revision": revision}),
        )
        .await
        .unwrap_or_default();
        let prompts = value["prompts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|prompt| {
                Some((
                    prompt["kind"].as_str()?.to_owned(),
                    prompt["text"].as_str()?.to_owned(),
                ))
            })
            .take(3)
            .collect();
        let named = match value["title"].as_str() {
            Some(title) => client::request(
                "session.rename",
                json!({"session_id": session, "title": title}),
            )
            .await
            .is_ok(),
            None => false,
        };
        Message::Suggested(session, revision, prompts, named)
    })
}

// A press on the composer both focuses it and dismisses an open menu, whose
// dismissal must not take the focus back to its trigger.
fn focus_unless_composing(trigger: &'static str) -> Task<ShellMessage> {
    iced::widget::operation::is_focused(COMPOSER).then(move |composing| {
        if composing {
            Task::none()
        } else {
            iced::widget::operation::focus(trigger)
        }
    })
}

impl Shell {
    pub(crate) fn assistant_subscription(&self) -> iced::Subscription<ShellMessage> {
        let ai = enzimos_shell::ai_readiness::changes().map(|usable| message(Message::Usable(usable)));
        if !self.desired_settings.assistant_enabled {
            return ai;
        }
        iced::Subscription::batch([
            ai,
            if self.assistant.choosing_approval && self.assistant.panel.is_some() {
                self.assistant
                    .terminal
                    .changes()
                    .map(|()| message(Message::TerminalChanged))
            } else {
                iced::Subscription::none()
            },
            if self.assistant.panel_opening
                || self.assistant.panel.is_some()
                || self.assistant.running.is_some()
            {
                client::service().map(|state| message(Message::Service(state)))
            } else {
                iced::Subscription::none()
            },
            self.assistant.attachment_loader.subscription(),
            if self.assistant.shortcuts
                || (self.assistant.panel.is_some()
                    && !self.desired_settings.assistant_shortcuts.is_empty())
            {
                shortcuts::subscription()
            } else {
                iced::Subscription::none()
            },
            if self.assistant.shortcuts {
                enzimos_shell::shortcut_map::key_labels_subscription()
                    .map(|labels| shortcuts::event(shortcuts::Message::Labels(labels)))
            } else {
                iced::Subscription::none()
            },
            if self.assistant.drag.is_some() {
                resize::subscription()
            } else {
                iced::Subscription::none()
            },
            if self.assistant.panel_opening || self.assistant.panel.is_some() {
                iced::time::every(Duration::from_secs(2)).map(|_| message(Message::CheckReadiness))
            } else {
                iced::Subscription::none()
            },
            if (self.assistant.running.is_some() && self.assistant.panel.is_some())
                || self.assistant.model_picker.download.is_some()
            {
                iced::time::every(Duration::from_millis(500)).map(|_| message(Message::Tick))
            } else {
                iced::Subscription::none()
            },
        ])
    }

    pub(crate) fn assistant_reflow(&mut self) {
        self.assistant.placement = None;
    }

    pub(crate) fn assistant_input_failed(&mut self, id: window::Id) -> Task<ShellMessage> {
        self.assistant.trigger = None;
        self.assistant.placement = None;
        self.assistant.retry = Some(Instant::now() + Duration::from_secs(2));
        self.finish_panel_close(id)
    }

    /// The screen around the Assistant, with a dock that keeps its place.
    fn assistant_surroundings(&self) -> Surroundings {
        use enzimos_shell::dock::{Position, Visibility};
        let sides = self.desktop_edges();
        let shown = self.dock.preferences.position != Position::Bar
            && self.dock.preferences.visibility != Visibility::Always
            && self.dock_active();
        Surroundings {
            metrics: self.metrics,
            bar: self.bar,
            sides: (sides.0 as f32, sides.1 as f32),
            dock: self
                .dock
                .geometry
                .as_ref()
                .filter(|_| shown && !self.dock.entries.is_empty())
                .map(|geometry| Dock {
                    body: geometry.body,
                    vertical: geometry.vertical,
                }),
            talk: self.assistant_hears(),
        }
    }

    /// Where the panel belongs. A quick question is always asked at the button.
    fn assistant_spot(&self) -> Spot {
        let settings = &self.desired_settings;
        if settings.assistant_place == AssistantPlace::Bar && !self.assistant.quick {
            Spot::Bar
        } else {
            Spot::Corner {
                corner: settings.assistant_corner,
                full: settings.assistant_full_height && self.metrics.islands.is_none(),
            }
        }
    }

    /// Whether the panel stands at the screen's full height.
    fn assistant_full(&self) -> bool {
        !self.assistant.quick
            && self.assistant.panel.as_ref().is_some_and(|pane| {
                pane.layout.tall && matches!(pane.spot, Spot::Corner { full: true, .. })
            })
    }

    /// Moves the open panel to the place chosen meanwhile.
    fn assistant_follow_place(&mut self) -> Task<ShellMessage> {
        let spot = self.assistant_spot();
        let Some(pane) = self
            .assistant
            .panel
            .as_mut()
            .filter(|pane| pane.visible && pane.started && pane.spot != spot)
        else {
            return Task::none();
        };
        // Its window already has the room to change height on the same side.
        if let (Spot::Corner { corner: old, .. }, Spot::Corner { corner, .. }) = (pane.spot, spot)
            && old == corner
            && pane.layout.tall
            && corner.right() == (pane.layout.side == iced::alignment::Horizontal::Right)
        {
            pane.spot = spot;
            return Task::none();
        }
        self.assistant.reopen = true;
        self.close_assistant()
    }

    /// Asks the compositor for the room the full-height panel takes now.
    fn assistant_reserve(&mut self) -> Task<ShellMessage> {
        let state = &self.assistant;
        if state.reserving || state.drag.is_some() {
            return Task::none();
        }
        let wanted = state
            .panel
            .as_ref()
            .filter(|pane| pane.visible && pane.started && pane.placed && self.assistant_full())
            .map(|pane| {
                let (left, right) = pane
                    .layout
                    .attachment
                    .insets(f32::from(self.metrics.radius));
                Reservation {
                    output: pane.output.clone(),
                    right: pane.layout.side == iced::alignment::Horizontal::Right,
                    width: self.assistant_body_width() - left - right,
                }
            });
        if wanted == state.reserved {
            return Task::none();
        }
        let Some(target) = wanted.clone().or_else(|| state.reserved.clone()) else {
            return Task::none();
        };
        self.assistant.reserving = true;
        let compositor = self.compositor.clone();
        perform(async move {
            let width = wanted.as_ref().map_or(0.0, |room| room.width);
            let result = compositor
                .reserve_assistant(&target.output, target.right, width)
                .await;
            Message::Reserved(wanted, result)
        })
    }

    /// What the Assistant's button shows now.
    fn assistant_notice(&self) -> Option<Notice> {
        let state = &self.assistant;
        if state.panel.is_some() || state.panel_opening || !self.chrome_shown() {
            return None;
        }
        if let Some(running) = &state.running {
            if let Some(request) = state.transcript.waiting() {
                return Some(Notice::Waiting { request });
            }
            return Some(Notice::Working {
                step: if running.loading_model {
                    tr("shell-loading-model").to_owned()
                } else {
                    state.transcript.step()
                },
            });
        }
        match state.outcome {
            Some(Outcome::Done) => {
                return Some(Notice::Done {
                    title: (!state.title.is_empty()).then(|| state.title.clone()),
                });
            }
            Some(Outcome::Failed) => return Some(Notice::Failed),
            None => {}
        }
        if self.desired_settings.assistant_in_bar() {
            return Some(Notice::Rest(state.pointed.filter(|_| state.hover)));
        }
        let rests = !self.desired_settings.assistant_autohide && !state.covered;
        (state.shown || rests).then_some(Notice::Rest(state.pointed.filter(|_| state.hover)))
    }

    /// Keeps what a hiding button said until it is gone.
    fn assistant_says(&mut self) -> Task<ShellMessage> {
        let notice = self.assistant_notice();
        let state = &mut self.assistant;
        match notice {
            Some(notice) => {
                state.said = notice;
                state.leaving = false;
                Task::none()
            }
            None if state.leaving || state.said == Notice::Rest(None) => Task::none(),
            None => {
                state.leaving = true;
                state.said_serial += 1;
                let serial = state.said_serial;
                perform(async move {
                    tokio::time::sleep(HIDDEN_AFTER).await;
                    Message::ButtonHidden(serial)
                })
            }
        }
    }

    /// Starts the microphone once the panel can take the words.
    fn assistant_talks(&mut self) -> Task<ShellMessage> {
        let state = &mut self.assistant;
        if state.talk.is_some_and(|since| since.elapsed() > TALK_WAITS) {
            state.talk = None;
        }
        let ready = state
            .panel
            .as_ref()
            .is_some_and(|pane| pane.started && pane.visible);
        if state.talk.is_none() || !ready || state.composer_waiting() {
            return Task::none();
        }
        state.talk = None;
        Task::done(message(Message::Speak))
    }

    pub(crate) fn assistant_sync(&mut self) -> Task<ShellMessage> {
        Task::batch([
            self.assistant_place(),
            self.assistant_follow_place(),
            self.assistant_reserve(),
            self.assistant_says(),
            self.assistant_talks(),
        ])
    }

    /// Whether the button offers the microphone.
    fn assistant_hears(&self) -> bool {
        self.system.dictation && self.assistant.dictation
    }

    fn assistant_beside_dock(&self) -> Option<Rectangle> {
        let screen = self.dock.geometry.as_ref()?.screen;
        let around = self.assistant_surroundings();
        around.dock?;
        let corner = self.desired_settings.assistant_corner;
        let rest = |around| trigger_layout(screen, &around, corner).rest;
        let moved = rest(around);
        (moved != rest(Surroundings { dock: None, ..around })).then_some(moved)
    }

    fn assistant_place(&mut self) -> Task<ShellMessage> {
        let placement = Placement {
            enabled: self.desired_settings.assistant_enabled,
            floats: !self.desired_settings.assistant_in_bar(),
            corner: self.desired_settings.assistant_corner,
            metrics: self.metrics,
            bar: self.bar,
            sides: self.desktop_edges(),
            beside_dock: self.assistant_beside_dock(),
            talk: self.assistant_hears(),
        };
        let autohide = self.desired_settings.assistant_autohide;
        let rearm = std::mem::replace(&mut self.assistant.wide_zone, autohide) != autohide;
        if self.assistant.placement == Some(placement)
            || self.assistant.retry.is_some_and(|due| Instant::now() < due)
        {
            return match &self.assistant.trigger {
                Some(trigger) if rearm => self.assistant_mapped(trigger.window),
                _ => Task::none(),
            };
        }
        self.assistant.retry = None;
        // Only the button follows the dock and the microphone; an open panel stays.
        let (beside_dock, talk) = (placement.beside_dock, placement.talk);
        let button_only = self
            .assistant
            .placement
            .is_some_and(|before| {
                placement
                    == Placement {
                        beside_dock,
                        talk,
                        ..before
                    }
            });
        self.assistant.placement = Some(placement);
        let serial = self.assistant.placement_serial.fetch_add(1, Ordering::Relaxed) + 1;
        self.assistant.shown = false;
        self.assistant.corner_hover = false;
        self.assistant.hover = false;
        self.assistant.focused = false;
        self.assistant.pointed = None;
        if !placement.enabled {
            let trigger = self
                .assistant
                .trigger
                .take()
                .map(|trigger| self.finish_panel_close(trigger.window));
            let compositor = self.compositor.clone();
            return Task::batch([
                trigger.unwrap_or_else(Task::none),
                self.force_close_assistant(),
                Task::future(async move { compositor.clear_assistant_edge().await }).discard(),
            ]);
        }
        let compositor = self.compositor.clone();
        let around = self.assistant_surroundings();
        let close = if self.assistant.panel.is_some() && !button_only {
            self.force_close_assistant()
        } else {
            Task::none()
        };
        Task::batch([
            close,
            perform(async move {
                Message::TriggerPlaced(
                    serial,
                    compositor
                        .place_assistant_trigger(around, placement.corner, None)
                        .await,
                )
            }),
        ])
    }

    fn assistant_reveal(&mut self, touch: bool) -> Task<ShellMessage> {
        if self.assistant.panel.is_some() || self.assistant.panel_opening {
            return Task::none();
        }
        if self.assistant.held() || touch {
            self.assistant.shown = true;
        }
        self.assistant.hide_serial += 1;
        if !self.assistant.shown || self.assistant.held() {
            return Task::none();
        }
        let serial = self.assistant.hide_serial;
        let delay = if touch { 1600 } else { 650 };
        perform(async move {
            tokio::time::sleep(Duration::from_millis(delay)).await;
            Message::HideDue(serial)
        })
    }

    pub(crate) fn assistant_message(&mut self, msg: Message) -> Task<ShellMessage> {
        let before = self.assistant.readiness_key();
        // With the panel closed only the button tells about a running turn.
        let told = (self.assistant.panel.is_none()
            && matches!(msg, Message::Turn(_, client::TurnEvent::Event(_))))
        .then(|| self.assistant_notice());
        let task = Task::batch([self.assistant_update(msg), self.assistant.read_picture()]);
        if told.is_some_and(|told| told == self.assistant_notice()) {
            self.quiet = true;
        }
        if self.assistant.readiness_key() == before {
            return task;
        }
        Task::batch([task, self.check_readiness()])
    }

    /// Reads AI readiness for the chat the composer sends to now. An online
    /// chat never waits, so it needs no read.
    fn check_readiness(&mut self) -> Task<ShellMessage> {
        let key = self.assistant.readiness_key();
        let visible = self.assistant.panel_opening || self.assistant.panel.is_some();
        if !visible
            || key.1.as_deref().is_some_and(|provider| provider != "local")
            || self.assistant.readiness_checking.as_ref() == Some(&key)
        {
            return Task::none();
        }
        self.assistant.readiness_checking = Some(key.clone());
        readiness(key)
    }

    fn assistant_update(&mut self, msg: Message) -> Task<ShellMessage> {
        match msg {
            Message::Attachments(event) => self.assistant_attachments(event),
            Message::Resize(event) => self.assistant_resize(event),
            Message::Models(event) => {
                let before = self.assistant.agent();
                let task = self.assistant_models(event);
                self.assistant.agent_changed(before.as_deref());
                task
            }
            Message::Shortcut(event) => self.assistant_shortcut(event),
            Message::Shortcuts(show) => {
                self.assistant.close_permissions();
                self.assistant.model_picker.close();
                self.assistant.shortcuts = show;
                if show {
                    self.assistant.history = false;
                    Task::none()
                } else {
                    Task::batch([
                        self.cancel_assistant_shortcut(),
                        iced::widget::operation::focus(COMPOSER),
                    ])
                }
            }
            Message::HistorySearch(query) => {
                self.assistant.history_search = query;
                self.assistant_pick_first()
            }
            Message::HistoryAction(action) => {
                if self.assistant.running.is_some() || self.assistant.approval_busy {
                    return Task::none();
                }
                self.assistant.error = None;
                let rename = matches!(action, Some(HistoryAction::Rename { .. }));
                self.assistant.history_action = action;
                iced::widget::operation::focus(if rename {
                    "assistant-chat-title"
                } else {
                    "assistant-search"
                })
            }
            Message::ChatTitle(value) => {
                if let Some(HistoryAction::Rename { title, .. }) =
                    &mut self.assistant.history_action
                {
                    *title = value.chars().take(60).collect();
                }
                Task::none()
            }
            Message::SaveHistoryAction => {
                let state = &mut self.assistant;
                if !state.history || state.approval_busy || state.running.is_some() {
                    return Task::none();
                }
                let Some(action) = state.history_action.clone() else {
                    return Task::none();
                };
                let (method, fields) = match &action {
                    HistoryAction::Rename { id, title } if !title.trim().is_empty() => (
                        "session.rename",
                        json!({"session_id": id, "title": title.trim()}),
                    ),
                    HistoryAction::Rename { .. } => return Task::none(),
                    HistoryAction::Delete { id, .. } => {
                        ("session.delete", json!({"session_id": id}))
                    }
                };
                state.approval_busy = true;
                perform(async move {
                    let result = client::request(method, fields).await;
                    Message::HistoryActionDone(action, result)
                })
            }
            Message::HistoryActionDone(action, result) => {
                self.assistant.approval_busy = false;
                if let Err(error) = result {
                    self.assistant.error = Some(error);
                    return Task::none();
                }
                self.assistant.history_action = None;
                self.assistant.error = None;
                if let HistoryAction::Delete { id, .. } = action {
                    let reset = if self.assistant.session.as_ref() == Some(&id) {
                        let reset = self.assistant_message(Message::NewChat);
                        self.assistant.history = true;
                        reset
                    } else {
                        Task::none()
                    };
                    self.assistant.drafts.remove(&Some(id));
                    return Task::batch([reset, list()]);
                }
                list()
            }
            Message::ModelSettings => Task::done(ShellMessage::SettingsPage("ai/chat")),
            Message::OpenSettings(page) => Task::done(ShellMessage::SettingsPage(page)),
            Message::CheckReadiness => self.check_readiness(),
            Message::Readiness(key, readiness) => {
                if self.assistant.readiness_checking.as_ref() == Some(&key) {
                    self.assistant.readiness_checking = None;
                }
                if key == self.assistant.readiness_key() {
                    // Until Try again has queued, the old failure is stale.
                    let readiness = match readiness {
                        Readiness::Failed(_) | Readiness::NeedsModel if self.assistant.retrying => {
                            Readiness::Preparing
                        }
                        readiness => readiness,
                    };
                    let became_ready =
                        readiness == Readiness::Ready && self.assistant.waiting_for_ai().is_some();
                    self.assistant.readiness = Some((key, readiness));
                    if became_ready {
                        self.assistant.model_picker.refresh()
                    } else {
                        Task::none()
                    }
                } else {
                    self.check_readiness()
                }
            }
            Message::RetryDownloads if self.assistant.retrying => Task::none(),
            Message::RetryDownloads => {
                let missing = self.assistant.waiting_for_ai() == Some(&Readiness::NeedsModel);
                self.assistant.retrying = true;
                self.assistant.readiness =
                    Some((self.assistant.readiness_key(), Readiness::Preparing));
                perform(async move {
                    let queued = tokio::task::spawn_blocking(move || {
                        enzimos_shell::welcome::queue_recommended(
                            &enzimos_shell::welcome::settings_program(),
                            if missing {
                                &[enzimos_shell::ai_services::ServiceId::Chat]
                            } else {
                                &[]
                            },
                        )
                    })
                    .await
                    .unwrap_or_else(|_| Err(tr("shell-model-download-interrupted").to_owned()));
                    Message::RetryQueued(queued)
                })
            }
            Message::RetryQueued(Ok(())) => {
                self.assistant.retrying = false;
                Task::none()
            }
            Message::RetryQueued(Err(error)) => {
                self.assistant.retrying = false;
                self.assistant.readiness =
                    Some((self.assistant.readiness_key(), Readiness::Failed(error)));
                Task::none()
            }
            Message::Pin(pinned) => self.save_setting(Change::AssistantPinned(pinned)),
            Message::Regenerate => self.assistant_revise(None),
            Message::EditLast => {
                if self.assistant.can_revise()
                    && let Some((prompt, _)) = self.assistant.transcript.last_user()
                {
                    let draft = std::mem::replace(
                        &mut self.assistant.composer,
                        text_editor::Content::with_text(prompt),
                    );
                    self.assistant.revision = Some(EditLast { draft });
                    self.assistant.error = None;
                    return iced::widget::operation::focus(COMPOSER);
                }
                Task::none()
            }
            Message::CancelEdit if self.assistant.running.is_none() => {
                self.assistant.cancel_edit();
                iced::widget::operation::focus(COMPOSER)
            }
            Message::CancelEdit => Task::none(),
            Message::Service(state) => {
                let ready = matches!(state, client::Service::Ready(_));
                let was_ready = self.assistant.service == Some(Ok(()));
                let before = (self.assistant.service.clone(), self.assistant.model.clone());
                self.assistant.service = Some(match state {
                    client::Service::Ready(model) => {
                        if self.assistant.session.is_none() && !model.is_empty() {
                            self.assistant.model = model;
                        }
                        Ok(())
                    }
                    client::Service::Failed(error) => Err(error),
                });
                if ready
                    && self
                        .assistant
                        .panel
                        .as_ref()
                        .is_some_and(|pane| pane.visible || !pane.started)
                {
                    if !self.assistant.loaded {
                        return self.assistant_load();
                    }
                    if !was_ready && self.assistant.running.is_none() {
                        return warmup(self.assistant.session.clone());
                    }
                }
                // The service repeats its state on every health check.
                if before == (self.assistant.service.clone(), self.assistant.model.clone()) {
                    self.quiet = true;
                }
                Task::none()
            }
            Message::TriggerPlaced(serial, result) => {
                if serial != self.assistant.placement_serial.load(Ordering::Relaxed) {
                    return Task::none();
                }
                match result {
                    Err(_) => {
                        self.assistant.placement = None;
                        self.assistant.retry = Some(Instant::now() + Duration::from_secs(2));
                        Task::none()
                    }
                    Ok((_, layout)) => {
                        let size = layout.window.size();
                        let mut replace = Task::none();
                        if let Some(trigger) = self.assistant.trigger.as_mut() {
                            if trigger.layout.window.size() == size {
                                trigger.layout = layout;
                                trigger.placed = false;
                                let id = trigger.window;
                                return self.assistant_mapped(id);
                            }
                            // Recreate the window because its initial geometry is fixed.
                            let old = trigger.window;
                            self.assistant.trigger = None;
                            replace = self.finish_panel_close(old);
                        }
                        let (id, open) = window::open(crate::window_settings(
                            "dev.enzim.AssistantTrigger",
                            size.width,
                            size.height,
                        ));
                        self.assistant.trigger = Some(Trigger {
                            window: id,
                            layout,
                            placed: false,
                        });
                        Task::batch([replace, open.map(ShellMessage::Opened)])
                    }
                }
            }
            Message::Usable(Usable { ai, dictation }) => {
                self.assistant.dictation = dictation;
                if std::mem::replace(&mut self.assistant.ai, ai) == ai {
                    return Task::none();
                }
                if self.settings_read_busy || self.settings_save_busy {
                    self.settings_reread = true;
                    return Task::none();
                }
                self.read_settings()
            }
            Message::Hover(on) => {
                self.assistant.hover = on;
                if !on {
                    self.assistant.pointed = None;
                }
                // The pointer leaves the keyboard on a button it only passed over.
                self.assistant.focused &= !on;
                self.assistant_reveal(false)
            }
            Message::Point(part) => {
                self.assistant.pointed = Some(part);
                Task::none()
            }
            Message::Talk => {
                self.assistant.quick = false;
                let open = self.open_assistant();
                let state = &mut self.assistant;
                if state.panel_opening || state.panel.is_some() {
                    state.talk = Some(Instant::now());
                }
                open
            }
            Message::DoneSeen(serial) => {
                if serial == self.assistant.outcome_serial
                    && self.assistant.outcome == Some(Outcome::Done)
                {
                    self.assistant.outcome = None;
                }
                Task::none()
            }
            Message::ButtonHidden(serial) => {
                if self.assistant.leaving && serial == self.assistant.said_serial {
                    self.assistant.leaving = false;
                    self.assistant.said = Notice::Rest(None);
                }
                Task::none()
            }
            // A click or a closing panel also leaves the focus here; only Tab uses it.
            Message::Tab(window) if self.assistant.owns_trigger(window) => {
                self.assistant.focused = true;
                self.assistant_reveal(false)
            }
            Message::Tab(_) => Task::none(),
            Message::Corner(contact) => {
                use enzimos_shell::commands::EdgeContact;
                if matches!(contact, EdgeContact::Covered | EdgeContact::Clear) {
                    self.assistant.covered = contact == EdgeContact::Covered;
                    return Task::none();
                }
                if !self.desired_settings.assistant_enabled
                    || self.desired_settings.assistant_in_bar()
                {
                    return Task::none();
                }
                match contact {
                    EdgeContact::Enter => {
                        self.assistant.corner_hover = true;
                        self.assistant.corner_serial = self.assistant.corner_serial.wrapping_add(1);
                        let serial = self.assistant.corner_serial;
                        perform(async move {
                            tokio::time::sleep(Duration::from_millis(140)).await;
                            Message::ShowCornerDue(serial)
                        })
                    }
                    EdgeContact::Leave => {
                        self.assistant.corner_hover = false;
                        self.assistant_reveal(false)
                    }
                    EdgeContact::Tap => self.assistant_reveal(true),
                    EdgeContact::Covered | EdgeContact::Clear => Task::none(),
                }
            }
            Message::ShowCornerDue(serial) => {
                if self.desired_settings.assistant_enabled
                    && !self.desired_settings.assistant_in_bar()
                    && self.assistant.corner_hover
                    && self.assistant.corner_serial == serial
                {
                    return self.assistant_reveal(false);
                }
                Task::none()
            }
            Message::HideDue(serial) => {
                if serial == self.assistant.hide_serial && !self.assistant.held() {
                    self.assistant.shown = false;
                }
                Task::none()
            }
            Message::Toggle => {
                if !self.desired_settings.assistant_enabled || !self.chrome_shown() {
                    return self.assistant_unavailable();
                }
                if self
                    .assistant
                    .panel
                    .as_ref()
                    .is_some_and(|pane| pane.visible)
                {
                    self.close_assistant()
                } else {
                    self.assistant.quick = false;
                    self.open_assistant()
                }
            }
            Message::Ask(question) => {
                if !self.desired_settings.assistant_enabled || !self.chrome_shown() {
                    return self.assistant_unavailable();
                }
                let visible = self
                    .assistant
                    .panel
                    .as_ref()
                    .is_some_and(|pane| pane.visible);
                let open = if visible {
                    Task::none()
                } else {
                    self.open_assistant()
                };
                let state = &self.assistant;
                let busy = state.running.is_some() || state.approval_busy || state.steering;
                let fresh = if busy {
                    Task::none()
                } else {
                    self.assistant_message(Message::NewChat)
                };
                let draft = !self.assistant.composer.text().trim().is_empty();
                // The last reading can be about an AI that Settings no longer
                // has: without a pick, the worker that opens the chat looks again.
                let waiting =
                    self.assistant.model_picker.picked() && self.assistant.composer_waiting();
                if draft || busy || waiting {
                    self.assistant
                        .composer
                        .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
                    let text = if draft {
                        format!("\n{question}")
                    } else {
                        question
                    };
                    self.assistant.composer.perform(text_editor::Action::Edit(
                        text_editor::Edit::Paste(Arc::new(text)),
                    ));
                    return Task::batch([open, fresh]);
                }
                // It stays in the field if it can't be sent yet.
                self.assistant.composer.perform(text_editor::Action::Edit(
                    text_editor::Edit::Paste(Arc::new(question)),
                ));
                let question = self.assistant.composer.text().trim().to_owned();
                let choice = self.assistant.model_picker.ask_choice();
                let send = self.assistant_send_to(question, choice);
                Task::batch([open, fresh, send])
            }
            Message::PanelPrepared(serial, result) => {
                if serial != self.assistant.panel_serial || !self.assistant.panel_opening {
                    return Task::none();
                }
                self.assistant.panel_opening = false;
                match result {
                    Err(error) => {
                        self.notice = Some(error);
                        Task::none()
                    }
                    Ok((output, layout)) => {
                        let size = layout.window.size();
                        let mut settings = crate::window_settings(
                            "dev.enzim.AssistantPanel",
                            size.width,
                            size.height,
                        );
                        settings.resizable = true;
                        let (id, open) = window::open(settings);
                        self.assistant.viewport = (layout.body.height - 180.0).max(200.0);
                        self.assistant.panel = Some(Pane {
                            window: id,
                            output,
                            layout,
                            drawn_height: None,
                            spot: self.assistant_spot(),
                            placed: false,
                            visible: false,
                            started: false,
                        });
                        let load = if !self.assistant.loaded {
                            self.assistant_load()
                        } else if self.assistant.running.is_none() {
                            warmup(self.assistant.session.clone())
                        } else {
                            Task::none()
                        };
                        Task::batch([
                            open.map(ShellMessage::Opened),
                            load,
                            self.assistant.model_picker.refresh(),
                        ])
                    }
                }
            }
            Message::PanelHeight(id, height) => {
                if let Some(pane) = self.assistant.panel.as_mut().filter(|p| p.window == id) {
                    pane.drawn_height = Some(height);
                }
                Task::none()
            }
            Message::Hidden(id) => {
                if self
                    .assistant
                    .panel
                    .as_ref()
                    .is_some_and(|pane| pane.window == id && !pane.visible)
                {
                    let close = self.force_close_assistant();
                    let reopen = std::mem::take(&mut self.assistant.reopen);
                    self.assistant.quick &= reopen;
                    if reopen {
                        Task::batch([close, self.open_assistant()])
                    } else {
                        close
                    }
                } else {
                    Task::none()
                }
            }
            Message::Quick => {
                let state = &self.assistant;
                if state.running.is_some() || state.approval_busy {
                    return self.open_assistant();
                }
                self.assistant.history = false;
                self.assistant.shortcuts = false;
                self.assistant.quick = true;
                self.open_assistant()
            }
            Message::FullHeight(full) => self.save_setting(Change::AssistantFullHeight(full)),
            Message::Place(place) => self.save_setting(Change::AssistantPlace(place)),
            Message::More(event) => self.assistant_more(&event),
            Message::Reserved(room, result) => {
                self.assistant.reserving = false;
                if let Err(error) = result {
                    eprintln!("enzimos-shell assistant: {error}");
                }
                self.assistant.reserved = room;
                Task::none()
            }
            Message::Suggested(session, revision, prompts, named) => {
                let state = &mut self.assistant;
                if state.session.as_deref() == Some(&session)
                    && state.completed == Some(revision)
                    && state.running.is_none()
                    && state.revision.is_none()
                {
                    state.transcript.suggest(prompts);
                }
                if named { list() } else { Task::none() }
            }
            Message::Suggestion(prompt) if self.assistant.running.is_none() => {
                self.assistant_send(prompt)
            }
            Message::Suggestion(_) => Task::none(),
            Message::Speak => Task::batch([
                iced::widget::operation::focus(COMPOSER),
                Task::done(ShellMessage::ToggleDictation),
            ]),
            Message::Pick(id) => {
                if self
                    .assistant
                    .preview
                    .as_ref()
                    .is_some_and(|preview| preview.id == id)
                {
                    return self.assistant_message(Message::Open(id));
                }
                self.assistant.history_action = None;
                let (task, reading) = preview(id.clone()).abortable();
                self.assistant.preview = Some(Preview {
                    id,
                    text: None,
                    _reading: reading.abort_on_drop(),
                });
                task
            }
            Message::Previewed(id, result) => {
                if let Some(preview) = self
                    .assistant
                    .preview
                    .as_mut()
                    .filter(|preview| preview.id == id)
                {
                    preview.text = Some(result);
                }
                Task::none()
            }
            Message::BlurTarget(serial, class) => {
                if self.assistant.dismiss_after_blur(serial, class.as_deref())
                    && self.assistant_closes_on_blur()
                {
                    self.close_assistant()
                } else {
                    Task::none()
                }
            }
            Message::Close => self.close_assistant(),
            Message::Sessions(Ok(sessions)) => {
                self.assistant.sessions = sessions;
                let shown = self.assistant.panel.is_some() || self.assistant.panel_opening;
                if shown
                    && self.assistant.session.is_none()
                    && !self.assistant.loaded
                    && !self.assistant.approval_busy
                {
                    self.assistant.loaded = true;
                    if let Some(latest) = self.assistant.sessions.first() {
                        let (id, title) = (latest.id.clone(), latest.title.clone());
                        self.assistant.switch_draft(Some(id.clone()));
                        self.assistant.title = title;
                        return Task::batch([self.assistant.fetch(id.clone()), warmup(Some(id))]);
                    }
                    return Task::batch([self.assistant_new_approval(), warmup(None)]);
                }
                self.assistant_title();
                if self.assistant.history {
                    return self.assistant_pick_first();
                }
                Task::none()
            }
            Message::Sessions(Err(error)) => {
                if self.assistant.panel.is_some() {
                    self.assistant.error = Some(error);
                }
                Task::none()
            }
            Message::Loaded(id, result) => {
                if self.assistant.session.as_deref() != Some(&id)
                    || self.assistant.running.is_some()
                {
                    return Task::none();
                }
                self.assistant.approval_busy = false;
                self.assistant.fetching = false;
                self.assistant.export_failed = result.is_err();
                match result {
                    Ok((value, sizes)) => {
                        self.assistant.approval_mode = ApprovalMode::read(&value["approval_mode"]);
                        self.assistant.screenshots = Screenshots::read(&value["screenshots"]);
                        value["model"]
                            .as_str()
                            .unwrap_or_default()
                            .clone_into(&mut self.assistant.model);
                        self.assistant.local_model =
                            (value["provider"] == "local").then(|| self.assistant.model.clone());
                        self.assistant.session_provider =
                            value["provider"].as_str().map(str::to_owned);
                        self.assistant.model_picker.session_level =
                            value["reasoning_effort"].as_str().map(str::to_owned);
                        self.assistant.completed = value["last_turn_revision"].as_u64();
                        self.assistant.interrupted = value["interrupted"] == true;
                        self.assistant.transcript.load(
                            value["items"].as_array().map_or(&[][..], Vec::as_slice),
                            sizes,
                        );
                        if self.assistant.interrupted {
                            self.assistant.transcript.interrupt();
                        }
                        value["title"]
                            .as_str()
                            .filter(|title| !title.trim().is_empty())
                            .unwrap_or_else(|| tr("shell-chat"))
                            .clone_into(&mut self.assistant.title);
                        self.assistant.error = None;
                        self.assistant.away = false;
                        iced::widget::operation::snap_to(
                            TRANSCRIPT,
                            iced::widget::scrollable::RelativeOffset::END,
                            iced::widget::operation::Animation::Instant,
                        )
                    }
                    Err(error) => {
                        self.assistant.error = Some(error);
                        Task::none()
                    }
                }
            }
            Message::Created(prompt, result) => {
                self.assistant.approval_busy = false;
                match result {
                    Ok((id, provider, model, level)) => {
                        self.assistant.model_picker.session_level = level;
                        self.assistant.model.clone_from(&model);
                        let local_model = (provider.as_deref() == Some("local")).then_some(model);
                        self.assistant.session = Some(id.clone());
                        self.assistant.session_provider = provider;
                        self.assistant.local_model = local_model;
                        self.assistant.clear_sent_draft(&prompt);
                        let files = std::mem::take(&mut self.assistant.files);
                        self.assistant_start(id, prompt, files, TurnRequest::New)
                    }
                    Err(error) => {
                        self.assistant.error = Some(error);
                        Task::batch([
                            models::State::recheck(),
                            iced::widget::operation::focus(COMPOSER),
                        ])
                    }
                }
            }
            Message::ModelResident(serial, resident) => {
                let Some(run) = self
                    .assistant
                    .running
                    .as_mut()
                    .filter(|run| run.serial == serial && run.checking_model)
                else {
                    return Task::none();
                };
                if run.loading_model && resident == Some(true) {
                    eprintln!(
                        "assistant model_ready_ms={}",
                        run.since.elapsed().as_millis()
                    );
                }
                match resident {
                    Some(false) => {
                        run.loading_model = true;
                        run.checking_model = true;
                    }
                    Some(true) => {
                        run.loading_model = false;
                        run.checking_model = false;
                    }
                    None => {
                        run.checking_model = true;
                    }
                }
                if run.checking_model
                    && let Some(model) = self.assistant.local_model.clone()
                {
                    return model_residency(serial, model, Duration::from_millis(250));
                }
                Task::none()
            }
            Message::Turn(serial, event) => {
                if self
                    .assistant
                    .running
                    .as_ref()
                    .is_none_or(|running| running.serial != serial)
                {
                    return Task::none();
                }
                match event {
                    client::TurnEvent::Resumed(approval, screenshots) => {
                        self.assistant.approval_mode = approval;
                        self.assistant.screenshots = screenshots;
                        Task::none()
                    }
                    client::TurnEvent::Event(event) => {
                        if matches!(
                            event["type"].as_str(),
                            Some(
                                "reasoning.delta"
                                    | "message.delta"
                                    | "message.completed"
                                    | "tool.started"
                                    | "approval.requested"
                                    | "turn.completed"
                            )
                        ) && let Some(run) = self.assistant.running.as_mut()
                        {
                            run.loading_model = false;
                            run.checking_model = false;
                        }

                        if event["type"] == "session.effort_cleared" {
                            self.assistant.model_picker.session_level = None;
                            return self.assistant.model_picker.refresh();
                        }
                        if event["type"] == "turn.started" {
                            if let Some(model) = event["model"].as_str() {
                                model.clone_into(&mut self.assistant.model);
                                if self.assistant.session_provider.as_deref() == Some("local") {
                                    self.assistant.local_model = Some(model.to_owned());
                                }
                            }
                            if let Some(run) = self.assistant.running.as_mut() {
                                run.started = !matches!(run.request, TurnRequest::Revise(_))
                                    || event["replacing"] == true;
                                match run.request {
                                    TurnRequest::Revise(_) if run.started => {
                                        self.assistant.transcript.replace_last(&run.prompt);
                                    }
                                    TurnRequest::RetryInterrupted => {
                                        self.assistant.transcript.retry_interrupted(&run.prompt);
                                    }
                                    _ => {}
                                }
                            }
                        }
                        if event["type"] == "turn.completed"
                            && event["status"] == "completed"
                            && let Some(run) = self.assistant.running.as_mut()
                        {
                            run.completed = event["sequence"].as_u64();
                        }
                        self.assistant.transcript.apply(&event);
                        if event["type"] == "approval.requested" {
                            return enzimos_shell::arm_delay::ArmGate::wake(message(Message::Tick));
                        }
                        Task::none()
                    }
                    client::TurnEvent::Finished(result) => {
                        let run = self.assistant.running.take().expect("turn serial matched");
                        let seen = self
                            .assistant
                            .panel
                            .as_ref()
                            .is_some_and(|pane| pane.visible);
                        self.assistant.outcome = match &result {
                            _ if seen => None,
                            Ok(status) if status == "cancelled" => None,
                            Ok(status) if status != "failed" => Some(Outcome::Done),
                            _ => Some(Outcome::Failed),
                        };
                        self.assistant.outcome_serial += 1;
                        let serial = self.assistant.outcome_serial;
                        let done = perform(async move {
                            tokio::time::sleep(DONE_SHOWN).await;
                            Message::DoneSeen(serial)
                        });
                        if matches!(result, Err(client::TurnError::Disconnected(_))) && run.started
                        {
                            self.assistant.interrupted = true;
                            self.assistant.completed = None;
                            self.assistant.cancel_edit();
                            self.assistant.transcript.interrupt();
                            return list();
                        }
                        let completed = matches!(&result, Ok(status) if status == "completed");
                        if let Some(previous) = run.previous
                            && (!completed || !run.started)
                        {
                            self.assistant.transcript = previous;
                            self.assistant.error = result.err().map(client::TurnError::text);
                            return iced::widget::operation::focus(COMPOSER);
                        }
                        self.assistant.interrupted = false;
                        self.assistant.completed = run.completed.filter(|_| completed);
                        if completed {
                            self.assistant.cancel_edit();
                        }
                        match result {
                            Ok(status) if status == "cancelled" => {
                                self.assistant
                                    .transcript
                                    .finish(Some(transcript::ReplyStatus::Cancelled));
                            }
                            Ok(status) if status == "failed" => self
                                .assistant
                                .transcript
                                .fail(tr("shell-assistant-request-unavailable")),
                            Ok(_) => self.assistant.transcript.finish(None),
                            Err(client::TurnError::PromptTooLong) => {
                                self.assistant.transcript.discard_live();
                                let draft = self.assistant.composer.text();
                                let restored = if draft.trim().is_empty() {
                                    run.prompt
                                } else {
                                    format!("{}\n{draft}", run.prompt)
                                };
                                if !prompt_too_long(&restored) {
                                    self.assistant.error =
                                        Some(client::TurnError::PromptTooLong.text());
                                }
                                self.assistant.composer =
                                    text_editor::Content::with_text(&restored);
                                self.assistant.files =
                                    std::mem::take(&mut self.assistant.last_files);
                            }
                            Err(error) => self.assistant.transcript.fail(&error.text()),
                        }
                        // Keep Ctrl+C with a transcript selection made while the reply streamed.
                        let focus =
                            iced::widget::operation::is_focused(SELECTION).then(|selected| {
                                if selected {
                                    Task::none()
                                } else {
                                    iced::widget::operation::focus(COMPOSER)
                                }
                            });
                        let next = match (&self.assistant.session, self.assistant.completed) {
                            (Some(session), Some(revision))
                                if self.assistant.session_provider.as_deref() != Some("local") =>
                            {
                                suggest(session.clone(), revision)
                            }
                            _ => Task::none(),
                        };
                        Task::batch([list(), focus, next, done])
                    }
                }
            }
            Message::Answered(key, result) => {
                if result.is_err() {
                    self.assistant.transcript.undecided(&key);
                    self.assistant.error = result.err();
                }
                Task::none()
            }
            Message::Steered(prompt, result) => {
                self.assistant.steering = false;
                match result {
                    Ok(_) => self.assistant.clear_sent_draft(&prompt),
                    Err(error) => self.assistant.error = Some(error),
                }
                Task::none()
            }
            Message::Edit(action) => {
                if self.assistant.revision.is_none() || self.assistant.running.is_none() {
                    self.assistant.composer.perform(action);
                }
                Task::none()
            }
            Message::Send => {
                let text = self.assistant.composer.text();
                if prompt_too_long(&text) {
                    return Task::none();
                }
                let text = text.trim().to_owned();
                if self.assistant.revision.is_some() {
                    return if text.is_empty() {
                        Task::none()
                    } else {
                        self.assistant_revise(Some(text))
                    };
                }
                if text.is_empty() && !self.assistant.files.is_empty() {
                    return self
                        .assistant_send(tr("shell-assistant-describe-attachments").to_owned());
                }
                if text.is_empty() {
                    return Task::none();
                }
                self.assistant_send(text)
            }
            Message::Retry => match (
                self.assistant.session.clone(),
                self.assistant.transcript.last_prompt(),
            ) {
                (Some(session), Some(prompt))
                    if self.assistant.running.is_none()
                        && !self.assistant.approval_busy
                        && !self.assistant.confirming()
                        && !self.assistant.steering
                        && !self.assistant.export_failed =>
                {
                    if self.assistant.interrupted {
                        self.assistant_start(
                            session,
                            prompt,
                            Vec::new(),
                            TurnRequest::RetryInterrupted,
                        )
                    } else {
                        self.assistant_start(
                            session,
                            prompt,
                            self.assistant.last_files.clone(),
                            TurnRequest::New,
                        )
                    }
                }
                _ => Task::none(),
            },
            Message::Stop => {
                if let Some(stop) = self
                    .assistant
                    .running
                    .as_mut()
                    .and_then(|run| run.stop.take())
                {
                    let _ = stop.send(());
                }
                Task::none()
            }
            Message::NewChat => {
                if self.assistant.running.is_some()
                    || self.assistant.approval_busy
                    || self.assistant.steering
                {
                    return Task::none();
                }
                let revoke = revoke_desktop_control(self.assistant.session.clone());
                if self.assistant.session.is_some() {
                    self.assistant.switch_draft(None);
                }
                self.assistant.completed = None;
                self.assistant.loaded = true;
                self.assistant.export_failed = false;
                let preference = self.assistant_new_approval();
                self.assistant.title = String::new();
                self.assistant.model_picker.close();
                self.assistant.transcript.clear();
                self.assistant.shortcuts = false;
                self.assistant.history = false;
                self.assistant.error = None;
                Task::batch([
                    revoke,
                    preference,
                    self.cancel_assistant_shortcut(),
                    iced::widget::operation::focus(COMPOSER),
                ])
            }
            Message::ShowRequest => Task::batch([
                self.cancel_assistant_shortcut(),
                self.assistant_message(Message::History(false)),
                self.assistant_message(Message::Latest),
            ]),
            Message::History(open) => {
                self.assistant.close_permissions();
                self.assistant.history_action = None;
                self.assistant.history = open;
                self.assistant.shortcuts = false;
                self.assistant.model_picker.close();
                self.assistant.preview = None;
                if open {
                    self.assistant.error = None;
                    self.assistant.history_search.clear();
                    Task::batch([
                        self.cancel_assistant_shortcut(),
                        list(),
                        iced::widget::operation::focus("assistant-search"),
                    ])
                } else {
                    iced::widget::operation::focus(COMPOSER)
                }
            }
            Message::Open(id) => {
                self.assistant.history_action = None;
                self.assistant.history = false;
                if self.assistant.running.is_some()
                    || self.assistant.approval_busy
                    || self.assistant.steering
                {
                    return Task::none();
                }
                if self.assistant.session.as_deref() == Some(&id) {
                    if self.assistant.export_failed {
                        return self.assistant.fetch(id);
                    }
                    return iced::widget::operation::focus(COMPOSER);
                }
                let revoke = revoke_desktop_control(self.assistant.session.clone());
                self.assistant.switch_draft(Some(id.clone()));
                self.assistant.approval_mode = ApprovalMode::Ask;
                self.assistant.screenshots = Screenshots::Off;
                self.assistant.close_permissions();
                self.assistant.title = self
                    .assistant
                    .sessions
                    .iter()
                    .find(|row| row.id == id)
                    .map(|row| row.title.clone())
                    .unwrap_or_default();
                self.assistant.transcript.clear();
                Task::batch([
                    revoke,
                    self.assistant.fetch(id),
                    iced::widget::operation::focus(COMPOSER),
                ])
            }
            Message::Toggled(key) => {
                self.assistant.transcript.toggle(&key);
                Task::none()
            }
            Message::ToggledCall(key, call) => {
                self.assistant.transcript.toggle_call(&key, call);
                Task::none()
            }
            Message::Decide(key, allow, remember) => match (
                self.assistant.session.clone(),
                self.assistant.transcript.decide(&key, allow),
            ) {
                (Some(session), Some((request, binding))) => perform(async move {
                    let result = client::request("approval.resolve", json!({"session_id": session, "request_id": request, "binding": binding, "allow": allow, "remember": remember})).await;
                    Message::Answered(key, result)
                }),
                _ => Task::none(),
            },
            Message::ShowApprovals(true)
                if !self.assistant.approval_busy && self.assistant.running.is_none() =>
            {
                self.assistant.model_picker.close();
                self.assistant.close_permissions();
                self.assistant.choosing_approval = true;
                Task::batch([
                    self.refresh_terminal(),
                    iced::widget::operation::focus(format!(
                        "assistant-approval-{}",
                        self.assistant.approval_mode.wire()
                    )),
                ])
            }
            Message::ShowApprovals(_) => {
                self.assistant.close_permissions();
                focus_unless_composing("assistant-approval-policy")
            }
            Message::DefaultRead(revision, mode) => {
                let state = &mut self.assistant;
                if revision == state.default_revision
                    && state.session.is_none()
                    && state.running.is_none()
                    && !state.approval_busy
                    && mode != ApprovalMode::Ask
                {
                    state.new_approval(mode);
                    return iced::widget::operation::focus("assistant-approval-cancel");
                }
                Task::none()
            }
            Message::TerminalChanged => self.refresh_terminal(),
            Message::TerminalRead(snapshot) => {
                let _ = self.assistant.terminal.accept(snapshot);
                Task::none()
            }
            Message::Terminal(action) => self.assistant_terminal(action),
            Message::TerminalSaved(result) => {
                self.assistant.terminal_busy = false;
                if self.assistant.choosing_approval {
                    self.assistant.terminal_error = result.err();
                    Task::batch([
                        self.refresh_terminal(),
                        iced::widget::operation::focus("assistant-command-access"),
                    ])
                } else {
                    self.assistant.error = result.err();
                    Task::none()
                }
            }
            Message::ChooseApproval(mode) => {
                if !self.assistant.choosing_approval
                    || self.assistant.confirming()
                    || self.assistant.approval_busy
                    || self.assistant.running.is_some()
                {
                    return Task::none();
                }
                if self.assistant.request_mode(mode) {
                    iced::widget::operation::focus("assistant-approval-cancel")
                } else {
                    self.assistant_apply_approval(mode)
                }
            }
            Message::ConfirmApproval(mode)
                if self.assistant.pending_mode == Some(mode)
                    && self.assistant.choosing_approval =>
            {
                self.assistant_apply_approval(mode)
            }
            Message::ConfirmApproval(_) => Task::none(),
            Message::ApprovalChanged(result, mode) => {
                self.assistant.approval_busy = false;
                match result {
                    Ok(()) => self.assistant.approval_mode = mode,
                    Err(error) => self.assistant.error = Some(error),
                }
                iced::widget::operation::focus("assistant-approval-policy")
            }
            Message::AllowDesktopControl => {
                if self.assistant.desktop_control_pending || self.assistant.running.is_some() {
                    return Task::none();
                }
                let Some(id) = self.assistant.session.clone() else {
                    return Task::none();
                };
                self.assistant.desktop_control_pending = true;
                self.assistant.close_permissions();
                self.assistant.error = None;
                perform(async move {
                    use enzimos_shell::desktop_control::{Request, request};
                    let result = request(&id, Request::Allow).await;
                    Message::DesktopControlFinished(id, result)
                })
            }
            Message::DesktopControlFinished(id, result) => {
                self.assistant.desktop_control_pending = false;
                if self.assistant.session.as_deref() == Some(id.as_str()) {
                    self.assistant.error = result.err();
                }
                Task::none()
            }
            Message::ChooseScreenshots(access) => {
                if self.assistant.running.is_some() || self.assistant.approval_busy {
                    return Task::none();
                }
                if let Some(id) = self.assistant.session.clone() {
                    self.assistant.approval_busy = true;
                    perform(async move {
                        let result = client::request(
                            "session.set_screenshots",
                            json!({"session_id": id, "screenshots": access.wire()}),
                        )
                        .await;
                        Message::ScreenshotsChanged(result, access)
                    })
                } else {
                    self.assistant.screenshots = access;
                    Task::none()
                }
            }
            Message::ScreenshotsChanged(result, access) => {
                self.assistant.approval_busy = false;
                match result {
                    Ok(value) if value["screenshots"] == access.wire() => {
                        self.assistant.screenshots = access;
                        self.assistant.error = None;
                    }
                    Ok(_) => {
                        self.assistant.error =
                            Some(tr("shell-agent-screenshots-unavailable").into());
                    }
                    Err(error) => self.assistant.error = Some(error),
                }
                Task::none()
            }
            Message::LinkFailed(session) => {
                if session != self.assistant.session {
                    return Task::none();
                }
                self.assistant.error = Some(tr("shell-the-app-could-not-open-this-result").into());
                Task::none()
            }
            Message::OpenCard(card::Open::Link(url)) => self.assistant_message(Message::Link(url)),
            Message::OpenCard(open) => {
                let Some(pane) = &self.assistant.panel else {
                    return Task::none();
                };
                window::request_activation_token(pane.window).map(move |token| {
                    let token = token.ok().map(window::ActivationToken::into_raw);
                    message(Message::OpenCardWith(open.clone(), token))
                })
            }
            Message::OpenCardWith(open, token) => {
                let session = self.assistant.session.clone();
                Task::perform(
                    async move { open.launch(token.as_deref()).await },
                    move |result| match result {
                        Ok(()) => ShellMessage::RegionInterior,
                        Err(_) => message(Message::LinkFailed(session)),
                    },
                )
            }
            Message::Link(url) => {
                let session = self.assistant.session.clone();
                if url.starts_with("https://") || url.starts_with("http://") {
                    Task::perform(
                        async move {
                            tokio::time::timeout(
                                std::time::Duration::from_secs(15),
                                tokio::process::Command::new("xdg-open")
                                    .kill_on_drop(true)
                                    .arg(url)
                                    .stdin(std::process::Stdio::null())
                                    .stdout(std::process::Stdio::null())
                                    .stderr(std::process::Stdio::null())
                                    .status(),
                            )
                            .await
                            .is_ok_and(|result| result.is_ok_and(|s| s.success()))
                        },
                        move |ok| {
                            if ok {
                                ShellMessage::RegionInterior
                            } else {
                                message(Message::LinkFailed(session))
                            }
                        },
                    )
                } else {
                    Task::none()
                }
            }
            Message::OpenSelectionMenu(at, text) => {
                self.assistant.selection_menu = Some(SelectionMenu::new(at, text));
                Task::none()
            }
            Message::SelectionMenu(event) => {
                let Some(menu) = &mut self.assistant.selection_menu else {
                    return Task::none();
                };
                let copy = menu.update(event);
                if !menu.state.is_open() {
                    self.assistant.selection_menu = None;
                }
                copy.map_or_else(Task::none, |text| {
                    self.assistant_message(Message::Copy(text))
                })
            }
            Message::Copy(text) => {
                iced::clipboard::write(text).map(|_| ShellMessage::RegionInterior)
            }
            Message::Measured(key, measurement) => {
                let transcript = &mut self.assistant.transcript;
                if transcript
                    .rows
                    .get(measurement.index)
                    .is_some_and(|row| row.key == key)
                {
                    self.assistant.scroll = transcript.measure(measurement, self.assistant.scroll);
                }
                Task::none()
            }
            Message::Scrolled(viewport) => {
                self.assistant.scroll = viewport.absolute_offset().y;
                self.assistant.viewport = viewport.bounds().height;
                let distance = enzui_widgets::tail_follow::distance_from_end(
                    self.assistant.scroll,
                    viewport.bounds().height,
                    viewport.content_bounds().height,
                );
                self.assistant.away = !enzui_widgets::tail_follow::is_at_end(distance);
                Task::none()
            }
            Message::Pictured(chat, path, picture) => {
                let state = &mut self.assistant;
                state.scroll = state
                    .transcript
                    .pictured(chat, &path, picture, state.scroll);
                state.reading.take_if(|reading| *reading == (chat, path));
                Task::none()
            }
            Message::Latest => {
                self.assistant.away = false;
                // Latest disappears at the end, so keyboard focus would otherwise be lost.
                Task::batch([
                    iced::widget::operation::snap_to(
                        TRANSCRIPT,
                        iced::widget::scrollable::RelativeOffset::END,
                        iced::widget::operation::Animation::Instant,
                    ),
                    iced::widget::operation::focus(COMPOSER),
                ])
            }
            Message::Placed(result) => {
                match result {
                    Ok(()) => {
                        if let Some(pane) = self.assistant.panel.as_mut() {
                            pane.placed = true;
                        }
                    }
                    Err(error) => eprintln!("enzimos-shell assistant: {error}"),
                }
                Task::none()
            }
            Message::TriggerMoved(id, result) => {
                match result {
                    Ok(true) => {
                        // The compositor reports again whether a window covers it.
                        if let Some(trigger) =
                            self.assistant.trigger.as_mut().filter(|t| t.window == id)
                        {
                            trigger.placed = true;
                        }
                    }
                    // A newer placement took over.
                    Ok(false) => {}
                    Err(error) => eprintln!("enzimos-shell assistant: {error}"),
                }
                Task::none()
            }
            Message::Tick => {
                self.assistant.now = Some(Instant::now());
                let picker = &mut self.assistant.model_picker;
                if let Some(id) = &picker.download
                    && let Some(reading) = enzimos_shell::local_ai::download::reading(id)
                {
                    if reading.pending() {
                        picker.progress = Some(reading);
                    } else {
                        if let enzimos_shell::local_ai::download::Phase::Failed(error) =
                            reading.phase
                        {
                            self.assistant.error = Some(error);
                        }
                        picker.download = None;
                        picker.progress = None;
                        return picker.refresh();
                    }
                }
                Task::none()
            }
        }
    }

    fn assistant_title(&mut self) {
        if let Some(session) = &self.assistant.session
            && let Some(row) = self
                .assistant
                .sessions
                .iter()
                .find(|row| &row.id == session)
        {
            self.assistant.title = row.title.clone();
        }
    }

    fn assistant_load(&mut self) -> Task<ShellMessage> {
        if self.assistant.service != Some(Ok(())) {
            return Task::none();
        }
        list()
    }

    fn assistant_new_approval(&mut self) -> Task<ShellMessage> {
        self.assistant.new_approval(ApprovalMode::Ask);
        let revision = self.assistant.default_revision;
        perform(async move {
            let mode = tokio::task::spawn_blocking(agent_harness::approval_default)
                .await
                .unwrap_or_default();
            Message::DefaultRead(revision, mode)
        })
    }

    fn refresh_terminal(&mut self) -> Task<ShellMessage> {
        if !self.assistant.choosing_approval {
            return Task::none();
        }
        Task::perform(self.assistant.terminal.refresh(), |snapshot| {
            message(Message::TerminalRead(snapshot))
        })
    }

    fn assistant_terminal(&mut self, action: terminal::Action) -> Task<ShellMessage> {
        let state = &mut self.assistant;
        if matches!(action, terminal::Action::Arm(_)) {
            state.terminal.request(action);
            return Task::none();
        }
        if !state.choosing_approval
            || state.pending_mode.is_some()
            || state.agent().is_some()
            || state.terminal_busy
            || state.approval_busy
            || (!matches!(action, terminal::Action::Cancel) && state.terminal_blocked().is_some())
        {
            return Task::none();
        }
        state.terminal_error = None;
        if let Some(on) = state.terminal.request(action) {
            state.terminal_busy = true;
            return perform(async move { Message::TerminalSaved(terminal::set(on).await) });
        }
        if state.terminal.confirming() {
            Task::batch([
                iced::widget::operation::focus("assistant-approval-cancel"),
                Task::perform(state.terminal.arm_after_delay(), |action| {
                    message(Message::Terminal(action))
                }),
            ])
        } else {
            iced::widget::operation::focus("assistant-command-access")
        }
    }

    fn assistant_apply_approval(&mut self, mode: ApprovalMode) -> Task<ShellMessage> {
        if self.assistant.running.is_some() || self.assistant.approval_busy {
            return Task::none();
        }
        self.assistant.close_permissions();
        self.assistant.error = None;
        if let Some(id) = self.assistant.session.clone() {
            self.assistant.approval_busy = true;
            perform(async move {
                Message::ApprovalChanged(client::set_approval_mode(&id, mode).await, mode)
            })
        } else {
            self.assistant.approval_mode = mode;
            iced::widget::operation::focus("assistant-approval-policy")
        }
    }

    fn assistant_send(&mut self, text: String) -> Task<ShellMessage> {
        let choice = self.assistant.model_picker.send_choice();
        self.assistant_send_to(text, choice)
    }

    /// Sends `text`; a new chat uses `choice`, or asks for one without it.
    fn assistant_send_to(
        &mut self,
        text: String,
        choice: Option<models::Choice>,
    ) -> Task<ShellMessage> {
        if self.assistant.approval_busy
            || self.assistant.confirming()
            || self.assistant.steering
            || self.assistant.export_failed
            || self.assistant.attachment_loader.busy()
        {
            return Task::none();
        }
        self.assistant.loaded = true;
        self.assistant.quick = false;
        self.assistant.history = false;
        self.assistant.close_permissions();
        self.assistant.model_picker.close();
        if self.assistant.running.is_some() {
            let Some(session) = self.assistant.session.clone() else {
                return Task::none();
            };
            self.assistant.steering = true;
            return Task::batch([
                perform(async move {
                    let result =
                        client::request("turn.steer", json!({"session_id": session, "text": text}))
                            .await;
                    Message::Steered(text, result)
                }),
                iced::widget::operation::focus(COMPOSER),
            ]);
        }
        match self.assistant.session.clone() {
            Some(session) => {
                self.assistant.clear_sent_draft(&text);
                let files = std::mem::take(&mut self.assistant.files);
                self.assistant_start(session, text, files, TurnRequest::New)
            }
            None => {
                let Some(choice) = choice else {
                    return self.assistant_models(models::Message::Open);
                };
                self.assistant.transcript.clear();
                self.assistant.approval_busy = true;
                let mode = self.assistant.approval_mode;
                let screenshots = self.assistant.screenshots;
                let effort = (!choice.provider.is_empty())
                    .then(|| self.assistant.model_picker.draft_effort())
                    .flatten();
                let picked = self.assistant.model_picker.picked();
                self.assistant.model.clone_from(&choice.model);
                perform(async move {
                    Message::Created(
                        text,
                        client::open(mode, screenshots, choice, picked, effort).await,
                    )
                })
            }
        }
    }

    fn assistant_revise(&mut self, edited: Option<String>) -> Task<ShellMessage> {
        let state = &self.assistant;
        if !state.can_revise()
            && !(edited.is_some() && state.revision.is_some() && state.revision_allowed())
        {
            return Task::none();
        }
        let (Some(session), Some((last, _)), Some(expected)) = (
            state.session.clone(),
            state.transcript.last_user(),
            state.completed,
        ) else {
            return Task::none();
        };
        let prompt = edited.unwrap_or_else(|| last.to_owned());
        self.assistant_start(session, prompt, Vec::new(), TurnRequest::Revise(expected))
    }

    fn assistant_start(
        &mut self,
        session: String,
        prompt: String,
        files: Vec<attachments::Attachment>,
        request: TurnRequest,
    ) -> Task<ShellMessage> {
        self.assistant.away = false;
        self.assistant.turn_serial += 1;
        let serial = self.assistant.turn_serial;
        let previous =
            (!matches!(request, TurnRequest::New)).then(|| self.assistant.transcript.clone());
        if previous.is_none() {
            self.assistant.interrupted = false;
            self.assistant.completed = None;
            self.assistant.transcript.begin(
                &prompt,
                files.iter().map(|file| file.name.to_string()).collect(),
            );
            self.assistant.last_files.clone_from(&files);
        }
        let (stop, cancelled) = tokio::sync::oneshot::channel();
        self.assistant.running = Some(Running {
            serial,
            since: Instant::now(),
            loading_model: false,
            checking_model: self.assistant.local_model.is_some(),
            stop: Some(stop),
            previous,
            request,
            prompt: prompt.clone(),
            started: false,
            completed: None,
        });
        self.assistant.now = Some(Instant::now());
        self.assistant.error = None;
        if self.assistant.title.is_empty() {
            self.assistant.title = prompt
                .split_whitespace()
                .take(6)
                .collect::<Vec<_>>()
                .join(" ");
        }
        let mode = self.assistant.approval_mode;
        let screenshots = self.assistant.screenshots;
        let mut payload = json!({"session_id": session, "approval_mode": mode.wire(),
            "screenshots": screenshots.wire()});
        let method = match request {
            TurnRequest::New => {
                payload["prompt"] = json!(prompt);
                payload["attachments"] = json!(
                    files
                        .iter()
                        .map(attachments::Attachment::wire)
                        .collect::<Vec<_>>()
                );
                "turn.start"
            }
            TurnRequest::Revise(expected) => {
                payload["prompt"] = json!(prompt);
                payload["expected_revision"] = json!(expected);
                "turn.revise"
            }
            TurnRequest::RetryInterrupted => "turn.retry",
        };
        let limit = client::turn_limit(self.assistant.session_provider.as_deref());
        Task::batch([
            Task::run(client::turn(method, payload, files, limit, cancelled), move |event| {
                message(Message::Turn(serial, event))
            }),
            self.assistant
                .local_model
                .clone()
                .map_or_else(Task::none, |model| {
                    model_residency(serial, model, Duration::ZERO)
                }),
            iced::widget::operation::focus(COMPOSER),
            iced::widget::operation::snap_to(
                TRANSCRIPT,
                iced::widget::scrollable::RelativeOffset::END,
                iced::widget::operation::Animation::Instant,
            ),
        ])
    }

    /// Shows the most recent match beside the Ask bar's list.
    fn assistant_pick_first(&mut self) -> Task<ShellMessage> {
        if self.desired_settings.assistant_place != AssistantPlace::Bar {
            return Task::none();
        }
        let state = &self.assistant;
        let picked = state.preview.as_ref().map(|preview| preview.id.as_str());
        let mut matches = state.matching_sessions();
        if matches.clone().any(|row| Some(row.id.as_str()) == picked) {
            return Task::none();
        }
        let first = matches
            .clone()
            .find(|row| state.session.as_deref() == Some(&row.id))
            .or_else(|| matches.next())
            .map(|row| row.id.clone());
        drop(matches);
        self.assistant.preview = None;
        first.map_or_else(Task::none, |id| self.assistant_message(Message::Pick(id)))
    }

    fn assistant_more(&mut self, event: &MenuButtonEvent) -> Task<ShellMessage> {
        if !self.assistant.more.state.is_open() {
            let settings = &self.desired_settings;
            let check = |on: bool| {
                if on {
                    CheckState::Checked
                } else {
                    CheckState::Unchecked
                }
            };
            let mut entries = vec![
                MenuEntryModel::command("quick", tr("shell-assistant-quick"))
                    .icon("message-circle")
                    .enabled(self.assistant.running.is_none() && !self.assistant.approval_busy),
                MenuEntryModel::separator("places"),
            ];
            for place in AssistantPlace::ALL {
                entries.push(
                    MenuEntryModel::command(place.key(), place.label())
                        .radio(true)
                        .check(check(settings.assistant_place == place)),
                );
            }
            if self.assistant_can_fill() {
                entries.push(
                    MenuEntryModel::command("full", tr("shell-assistant-full-height"))
                        .check(check(settings.assistant_full_height)),
                );
            }
            entries.extend([
                MenuEntryModel::separator("panel"),
                MenuEntryModel::command("pin", tr("shell-assistant-pin-panel"))
                    .check(check(settings.assistant_pinned)),
                MenuEntryModel::command("shortcuts", tr("shell-assistant-shortcuts"))
                    .icon("keyboard"),
                MenuEntryModel::command("settings", tr("shell-assistant-settings-open"))
                    .icon("settings"),
            ]);
            self.assistant.more.model = MenuModel::new(entries);
        }
        let more = &mut self.assistant.more;
        let Some(id) =
            enzui_widgets::menu_button::apply_event(&mut more.model, &mut more.state, event)
        else {
            return Task::none();
        };
        let settings = &self.desired_settings;
        let next = match id.as_str() {
            "quick" => Message::Quick,
            "full" => Message::FullHeight(!settings.assistant_full_height),
            "pin" => Message::Pin(!settings.assistant_pinned),
            "shortcuts" => Message::Shortcuts(true),
            "settings" => Message::ModelSettings,
            place => match AssistantPlace::from_key(place) {
                Some(place) if place != settings.assistant_place => Message::Place(place),
                _ => return Task::none(),
            },
        };
        self.assistant_message(next)
    }

    /// Asked for without an AI, the Assistant offers to set one up.
    fn assistant_unavailable(&self) -> Task<ShellMessage> {
        if self.assistant.wanted && !self.assistant.ai && self.chrome_shown() {
            Task::done(ShellMessage::SettingsPage("ai"))
        } else {
            Task::none()
        }
    }

    pub(crate) fn open_assistant(&mut self) -> Task<ShellMessage> {
        if !self.desired_settings.assistant_enabled || !self.chrome_shown() {
            return self.assistant_unavailable();
        }
        self.assistant.focus_serial += 1;
        self.assistant.shown = false;
        self.assistant.hover = false;
        self.assistant.outcome = None;
        self.assistant.pointed = None;
        self.assistant.now = Some(Instant::now());
        self.assistant.reopen = false;
        if let Some(pane) = self.assistant.panel.as_mut() {
            pane.visible = true;
            let window = pane.window;
            return Task::batch([
                self.check_readiness(),
                if self.assistant.loaded && self.assistant.running.is_none() {
                    warmup(self.assistant.session.clone())
                } else {
                    Task::none()
                },
                window::gain_focus(window),
                iced::widget::operation::focus(COMPOSER),
            ]);
        }
        if self.assistant.panel_opening {
            return Task::none();
        }
        self.assistant.panel_opening = true;
        self.assistant.panel_serial += 1;
        let serial = self.assistant.panel_serial;
        let compositor = self.compositor.clone();
        let (around, spot) = (self.assistant_surroundings(), self.assistant_spot());
        Task::batch([
            self.check_readiness(),
            perform(async move {
                Message::PanelPrepared(
                    serial,
                    compositor.place_assistant_panel(around, spot, false).await,
                )
            }),
        ])
    }

    pub(crate) fn close_assistant(&mut self) -> Task<ShellMessage> {
        self.assistant.attachment_loader.cancel();
        self.assistant.drag = None;
        self.assistant.selection_menu = None;
        self.assistant.model_picker.close();
        self.assistant.more.state.close(enzui_core::menu_model::CloseCause::Host);
        self.assistant.close_permissions();
        self.assistant.talk = None;
        self.assistant.panel_opening = false;
        self.assistant.history_action = None;
        self.assistant.history = false;
        self.assistant.shortcuts = false;
        let cancel = self.cancel_assistant_shortcut();
        let close = match self.assistant.panel.as_mut() {
            Some(pane) if pane.started => {
                pane.visible = false;
                Task::none()
            }
            Some(_) => self.force_close_assistant(),
            None => Task::none(),
        };
        Task::batch([cancel, close])
    }

    pub(crate) fn force_close_assistant(&mut self) -> Task<ShellMessage> {
        self.assistant.attachment_loader.cancel();
        self.assistant.drag = None;
        self.assistant.selection_menu = None;
        self.assistant.model_picker.close();
        self.assistant.more.state.close(enzui_core::menu_model::CloseCause::Host);
        self.assistant.close_permissions();
        self.assistant.talk = None;
        self.assistant.panel_opening = false;
        let cancel = self.cancel_assistant_shortcut();
        let Some(pane) = self.assistant.panel.take() else {
            return cancel;
        };
        // Pressing the button can nudge its window; it returns to its corner.
        let trigger = self
            .assistant
            .trigger
            .as_ref()
            .map(|trigger| trigger.window);
        let place = trigger.map_or_else(Task::none, |id| self.assistant_mapped(id));
        Task::batch([cancel, self.finish_panel_close(pane.window), place])
    }

    pub(crate) fn assistant_popup_bounds(&self) -> Option<(&str, iced::Rectangle, bool)> {
        use iced::alignment::Horizontal;
        let pane = self.assistant.panel.as_ref()?;
        let layout = &pane.layout;
        let window = layout.window;
        let margin = enzimos_shell::reveal::margins(layout.bottom, layout.attachment);
        let width = self.assistant_body_width();
        let height = if self.assistant_full() {
            window.height
        } else if self.assistant.quick || self.assistant_in_bar() {
            (pane.drawn_height? - margin.top - margin.bottom).max(0.0)
        } else {
            layout.body.height
        };
        let x = match layout.side {
            Horizontal::Left => window.x + margin.left,
            Horizontal::Right => window.x + window.width - margin.right - width,
            Horizontal::Center => window.center_x() - width / 2.0,
        };
        let y = if layout.bottom {
            window.y + window.height - margin.bottom - height
        } else {
            window.y + margin.top
        };
        Some((
            &pane.output,
            iced::Rectangle {
                x,
                y,
                width,
                height,
            },
            self.assistant_transient(),
        ))
    }

    fn assistant_transient(&self) -> bool {
        self.desired_settings.assistant_close_on_blur
            && !self.desired_settings.assistant_pinned
            && !self.assistant_full()
    }

    pub(crate) fn assistant_closes_on_blur(&self) -> bool {
        self.assistant_transient()
            && !self.assistant.attachment_loader.choosing()
            && self
                .assistant
                .panel
                .as_ref()
                .is_some_and(|pane| pane.started && pane.visible)
    }

    pub(crate) fn assistant_window_event(
        &mut self,
        id: window::Id,
        event: &window::Event,
    ) -> Task<ShellMessage> {
        if self.assistant.owns_trigger(id) {
            match event {
                window::Event::Closed => {
                    self.assistant.trigger = None;
                    self.assistant.placement = None;
                }
                window::Event::Unfocused => {
                    self.assistant.focused = false;
                    return self.assistant_reveal(false);
                }
                _ => {}
            }
            return Task::none();
        }
        match event {
            window::Event::Focused => {
                self.assistant.focus_serial += 1;
                if let Some(pane) = self
                    .assistant
                    .panel
                    .as_mut()
                    .filter(|pane| pane.window == id && !pane.started)
                {
                    pane.visible = true;
                    pane.started = true;
                    return iced::widget::operation::focus(COMPOSER);
                }
                models::State::recheck()
            }
            window::Event::Unfocused => {
                self.assistant.drag = None;
                let cancel = self.cancel_assistant_shortcut();
                if !self.assistant_closes_on_blur() {
                    return cancel;
                }
                // Wayland reports focus loss without identifying the receiving window.
                self.assistant.focus_serial += 1;
                let serial = self.assistant.focus_serial;
                let compositor = self.compositor.clone();
                Task::batch([
                    cancel,
                    perform(
                        async move { Message::BlurTarget(serial, compositor.active_class().await) },
                    ),
                ])
            }
            window::Event::CloseRequested => self.close_assistant(),
            window::Event::Closed => {
                if self.assistant.owns_panel(id) {
                    self.assistant.panel = None;
                }
                Task::none()
            }
            _ => Task::none(),
        }
    }

    // Re-apply placement after mapping in case the compositor window list lagged or nudged it.
    pub(crate) fn assistant_mapped(&mut self, id: window::Id) -> Task<ShellMessage> {
        let compositor = self.compositor.clone();
        let around = self.assistant_surroundings();
        let corner = self.desired_settings.assistant_corner;
        let zone = match (
            !self.desired_settings.assistant_in_bar(),
            self.desired_settings.assistant_autohide,
        ) {
            (false, _) => Zone::Off,
            (true, false) => Zone::Corner,
            (true, true) => Zone::Button,
        };
        let spot = self
            .assistant
            .panel
            .as_ref()
            .map_or_else(|| self.assistant_spot(), |pane| pane.spot);
        let trigger = self.assistant.owns_trigger(id);
        let current = Arc::clone(&self.assistant.placement_serial);
        let serial = current.load(Ordering::Relaxed);
        let delays = if trigger {
            vec![Duration::ZERO, Duration::from_millis(400)]
        } else {
            vec![Duration::ZERO]
        };
        Task::batch(delays.into_iter().map(|delay| {
            let (compositor, current) = (compositor.clone(), Arc::clone(&current));
            perform(async move {
                tokio::time::sleep(delay).await;
                // The compositor's window list can lag the map event.
                let mut result = Err(String::new());
                for _ in 0..20 {
                    result = if trigger {
                        if current.load(Ordering::Relaxed) != serial {
                            return Message::TriggerMoved(id, Ok(false));
                        }
                        compositor
                            .place_assistant_trigger(around, corner, Some(zone))
                            .await
                            .map(|_| true)
                    } else {
                        compositor
                            .place_assistant_panel(around, spot, true)
                            .await
                            .map(|_| true)
                    };
                    if result.is_ok() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(8)).await;
                }
                if trigger {
                    Message::TriggerMoved(id, result)
                } else {
                    Message::Placed(result.map(|_| ()))
                }
            })
        }))
    }

    pub(crate) fn assistant_escape(&mut self, id: window::Id) -> Task<ShellMessage> {
        if self.assistant.owns_panel(id) {
            if self.assistant.choosing_approval {
                return self.assistant_message(Message::ShowApprovals(false));
            }
            if self.assistant.history_action.is_some() {
                return self.assistant_message(Message::HistoryAction(None));
            }
            if self.assistant.history || self.assistant.shortcuts {
                self.assistant.history = false;
                return self.assistant_message(Message::Shortcuts(false));
            }
            if self.assistant.revision.is_some() && self.assistant.running.is_none() {
                return self.assistant_message(Message::CancelEdit);
            }
            return self.close_assistant();
        }
        Task::none()
    }
}

#[cfg(test)]
mod approval_tests {
    use super::*;

    #[test]
    fn consent_borrows_focus_without_dismissing_the_panel() {
        let mut state = State::default();
        let serial = state.focus_serial;
        assert!(!state.dismiss_after_blur(serial, Some("dev.enzim.AgentConsent")));
        assert!(!state.dismiss_after_blur(serial, Some("dev.enzim.PortalAccess")));
        assert!(state.dismiss_after_blur(serial, Some("dev.enzim.Calendar")));
        assert!(state.dismiss_after_blur(serial, None));
        state.focus_serial += 1;
        assert!(!state.dismiss_after_blur(serial, Some("dev.enzim.Calendar")));
    }

    #[test]
    fn permission_increases_require_a_matching_confirmation() {
        use ApprovalMode::{AllowAll, Ask, WorkspaceEdits};
        for (from, to, prompt) in [
            (Ask, WorkspaceEdits, true),
            (Ask, AllowAll, true),
            (WorkspaceEdits, AllowAll, true),
            (AllowAll, WorkspaceEdits, false),
            (AllowAll, Ask, false),
            (WorkspaceEdits, Ask, false),
            (Ask, Ask, false),
        ] {
            let mut state = State {
                approval_mode: from,
                choosing_approval: true,
                ..State::default()
            };
            assert_eq!(state.request_mode(to), prompt);
            assert_eq!(state.pending_mode, prompt.then_some(to));
            assert_eq!(state.approval_mode, from);
            state.close_permissions();
            assert!(!state.confirming());
            assert_eq!(state.approval_mode, from);
        }
    }

    #[test]
    fn built_in_models_and_an_unavailable_service_disable_the_terminal() {
        let mut state = State {
            session: Some("chat".into()),
            session_provider: Some("local".into()),
            service: Some(Ok(())),
            ..State::default()
        };
        for model in ["minicpm5-1b", "qwen3.5-0.8b", "lfm3-vl-2b"] {
            state.model = model.into();
            assert!(state.terminal_unavailable().is_some());
        }
        state.model = "custom".into();
        assert!(state.terminal_unavailable().is_none());
        state.service = Some(Err("offline".into()));
        assert_eq!(state.terminal_unavailable(), Some("offline"));
    }

    #[test]
    fn a_permission_level_does_not_carry_over_to_another_agent() {
        let mut state = State {
            approval_mode: ApprovalMode::AllowAll,
            ..State::default()
        };
        state.agent_changed(None);
        assert_eq!(state.approval_mode, ApprovalMode::AllowAll);
        state.agent_changed(Some("agent-codex"));
        assert_eq!(state.approval_mode, ApprovalMode::Ask);
    }

    #[test]
    fn an_agent_program_has_no_terminal_switch() {
        let mut state = State {
            session: Some("chat".into()),
            session_provider: Some("ollama".into()),
            service: Some(Ok(())),
            ..State::default()
        };
        assert!(state.agent().is_none());
        state.session_provider = Some("agent-codex".into());
        assert_eq!(state.agent().as_deref(), Some("agent-codex"));
    }

    #[test]
    fn settings_workspace_default_uses_the_picker_warning_on_every_new_chat() {
        let mut config = agent_harness::starter();
        agent_harness::apply(
            &mut config,
            &agent_harness::Edit::ApprovalDefault(ApprovalMode::WorkspaceEdits),
        )
        .unwrap();
        let preferred = agent_harness::summary(&config).approval_default;
        let mut chat = State::default();
        for _ in 0..2 {
            chat.new_approval(preferred);
            assert_eq!(chat.approval_mode, ApprovalMode::Ask);
            assert_eq!(chat.pending_mode, Some(ApprovalMode::WorkspaceEdits));
            assert!(chat.choosing_approval);
            chat.close_permissions();
            assert!(!chat.confirming());
            assert_eq!(chat.approval_mode, ApprovalMode::Ask);
        }
    }

    #[test]
    fn an_allow_all_default_starts_a_new_chat_in_ask_pending_confirmation() {
        let mut chat = State {
            approval_mode: ApprovalMode::AllowAll,
            screenshots: Screenshots::Vision,
            ..State::default()
        };
        chat.new_approval(ApprovalMode::AllowAll);
        assert_eq!(chat.approval_mode, ApprovalMode::Ask);
        assert!(chat.confirming() && chat.choosing_approval);
        assert_eq!(chat.screenshots, Screenshots::Off);

        chat.new_approval(ApprovalMode::Ask);
        assert_eq!(chat.approval_mode, ApprovalMode::Ask);
        assert!(!chat.confirming() && !chat.choosing_approval);
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;
    use enzui_core::{
        context_menu::Point,
        menu_model::{CheckState, CloseCause},
    };

    #[test]
    fn only_copy_returns_the_selected_excerpt() {
        let at = InvocationKind::Pointer(Point::new(10.0, 20.0));
        let mut menu = SelectionMenu::new(at, "first\nsecond".into());
        let copy = ContextMenuEvent::Activated {
            id: "copy".into(),
            check: CheckState::None,
        };
        assert_eq!(menu.update(copy).as_deref(), Some("first\nsecond"));
        assert!(!menu.state.is_open(), "copy dismisses the selection menu");
        let mut menu = SelectionMenu::new(at, "other".into());
        assert_eq!(
            menu.update(ContextMenuEvent::Dismissed(CloseCause::Escape)),
            None
        );
    }
}

#[cfg(test)]
mod readiness_tests {
    use super::*;

    fn failed() -> Readiness {
        Readiness::Failed("no model".to_owned())
    }

    #[test]
    fn an_online_session_never_waits_for_local_setup() {
        let mut state = State {
            session: Some("chat".to_owned()),
            session_provider: Some("openai".to_owned()),
            ..State::default()
        };
        state.readiness = Some(((Some("chat".to_owned()), None), failed()));
        assert!(state.waiting_for_ai().is_none());
    }

    #[test]
    fn a_local_chat_waits_for_its_first_reading_unless_the_ai_was_ready() {
        let mut state = State {
            session: Some("chat".to_owned()),
            session_provider: Some("local".to_owned()),
            ..State::default()
        };
        assert!(state.composer_waiting());
        state.readiness = Some(((None, None), failed()));
        assert!(state.composer_waiting());
        state.readiness = Some(((None, None), Readiness::Ready));
        assert!(!state.composer_waiting());
        state.session_provider = Some("openai".to_owned());
        state.readiness = None;
        assert!(!state.composer_waiting());
    }

    #[test]
    fn a_result_only_gates_the_chat_it_was_read_for() {
        let mut state = State {
            session: Some("chat".to_owned()),
            session_provider: Some("local".to_owned()),
            ..State::default()
        };
        state.readiness = Some(((None, Some("local".to_owned())), failed()));
        assert!(state.waiting_for_ai().is_none());
        state.readiness = Some((state.readiness_key(), failed()));
        assert_eq!(state.waiting_for_ai(), Some(&failed()));
    }
}
