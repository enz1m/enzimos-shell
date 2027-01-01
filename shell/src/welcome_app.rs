//! First-login setup and a guide to the desktop’s keyboard shortcuts.

#[path = "welcome_disk_unlock.rs"]
mod disk_unlock;
#[path = "welcome_pages.rs"]
mod pages;
#[path = "settings_preview_scene.rs"]
mod scene;
#[path = "theme_preview.rs"]
mod theme_preview;
#[path = "welcome_tutorial.rs"]
mod tutorial;

use enzimos_shell::agent_setup;
use enzimos_shell::ai_recommended::{self, Plan};
use enzimos_shell::ai_services::ServiceId;
use enzimos_shell::i18n::tr;
use enzimos_shell::local_ai::{self, Online, ProviderEdit};
use enzimos_shell::network_connectivity::{self, Connectivity};
use enzimos_shell::plugins::{
    store::{Record as PluginRecord, Store as PluginStore},
    worker::runtime_available,
};
use enzimos_shell::settings::{AssistantEntry, BarEdge, Change, Metric, Settings, Store, TextStep};
use enzimos_shell::shell_style::ShellStyle;
use enzimos_shell::shortcut_map;
use enzimos_shell::system_settings::display::{self, Displays};
use enzimos_shell::theme_palette::{self, PRESETS, Scheme, Seed, Style};
use enzimos_shell::theme_presets::Choices;
use enzimos_shell::tr;
use enzimos_shell::welcome::{self, Ai, Completion, Launch};
use enzui_core::semantics::{Role, Semantics};
use enzui_core::theme_file::integration::{ThemeEvent, ThemeIntegration};
use enzui_core::wizard::Wizard;
use enzui_security::secret::SecretText;
use enzui_theme::EnzThemeMode;
use enzui_widgets::{
    app_shell::{ShellLayout, enz_app_shell},
    banner::{BannerTone, enz_banner},
    button::{ButtonKind, enz_button},
    color_swatch::enz_color_swatch,
    key_badge::enz_key_badge,
    motion::fade_on_change,
    preferences_row::enz_preferences_row,
    pressable::{PressableStyle, enz_pressable},
    scroll_view::enz_scroll_view,
    secure_field::enz_secure_field,
    semantics_container::SemanticsContainer,
    slider::enz_slider,
    text::{TextAlign, TextSize, TextTone, enz_text},
    title_bar::enz_title_bar,
    wizard::WizardEvent,
};
use iced::widget::{Space, column, container, row, svg};
use iced::{Alignment, Element, Length, Subscription, Task};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Pages before Disk unlock, which is added when enrollment is available.
// Matches the Settings display confirmation.
const SCALE_CONFIRM: Duration = Duration::from_secs(15);
const PROVIDERS: [(&str, &str); 3] = [
    ("openrouter", "OpenRouter"),
    ("openai", "OpenAI"),
    ("groq", "Groq"),
];

fn css(color: iced::Color) -> String {
    theme_palette::hex(color)
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Secret(String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Message {
    Theme(Box<ThemeEvent>),
    KeyLabels(shortcut_map::KeyLabels),
    DiskUnlock(disk_unlock::Message),
    Wizard(WizardEvent),
    Loaded(Result<Settings, String>),
    DockRead(Result<Option<DockSetting>, String>),
    ShowDock(bool),
    DockSaved(Result<DockSetting, String>),
    ThemeRead(Choices),
    Change(Change),
    KeyboardSearch(Option<String>),
    KeyboardSelected(String),
    Saved(Result<Settings, String>),
    Dark(bool),
    Choose(Choices),
    ThemeSaved(Result<Choices, String>),
    DisplaysRead(Displays),
    Scale(f64),
    PlaceWindow,
    ScaleApplied(Result<Vec<display::Change>, String>),
    KeepScale,
    RevertScale,
    Reverted(Result<(), String>),
    Tick(Instant),
    AiEnabled(bool),
    Dictation(bool),
    Accounts(agent_setup::Message),
    Network(Connectivity),
    Provider(usize),
    Key(Secret),
    Reveal,
    AddProvider,
    ProviderAdded(Result<String, String>),
    /// The suggested models still missing; `None` without a catalog.
    PlanRead(Option<Plan>),
    Finished(Result<Option<String>, Failure>),
    CloseAnyway,
    CloseRequested,
    /// The scale slider moved to this stop.
    ScaleSlide(f32),
    ScaleDragStart,
    ScaleRelease,
    ProviderOpen,
    /// The page's natural size, and the space it has.
    Fit(iced::Size),
    Viewport(iced::Size),
    Tour(tutorial::Tour),
    /// Settings read again for the tour, which describes them as saved.
    TourSettings(Result<Settings, String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    Queue(String),
    DiskUnlock(String),
    Ai(String),
    Record(String),
}

struct PendingScale {
    previous: Vec<display::Change>,
    deadline: Instant,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct DockSetting {
    digest: [u8; 32],
    shown: bool,
}

impl From<PluginRecord> for DockSetting {
    fn from(record: PluginRecord) -> Self {
        Self {
            digest: record.digest(),
            shown: record.enabled() && record.config()["visible"] != false,
        }
    }
}

pub(crate) struct Welcome {
    themes: ThemeIntegration,
    wizard: Wizard,
    steps: Vec<pages::Page>,
    /// An AI was set up before Welcome opened, beside on-device AI.
    had_account: bool,
    store: Store,
    settings: Settings,
    keyboard_search: Option<String>,
    keyboards: Vec<(String, String)>,
    system_layouts: Vec<String>,
    key_labels: shortcut_map::KeyLabels,
    loaded: bool,
    writes: VecDeque<Change>,
    writing: bool,
    dock: Option<DockSetting>,
    dock_writing: bool,
    choices: Choices,
    displays: Option<Displays>,
    changing_scale: bool,
    scale: Option<PendingScale>,
    now: Instant,
    ai: bool,
    dictation: bool,
    dictation_changed: bool,
    accounts: agent_setup::State,
    /// Known to have no internet.
    offline: bool,
    /// This computer's memory in MiB.
    memory: Option<u64>,
    provider: usize,
    key: Secret,
    reveal: bool,
    adding: bool,
    added: Vec<String>,
    plan: Option<Option<Plan>>,
    plan_loading: bool,
    ai_choice: Option<bool>,
    queue_failed: bool,
    finishing: bool,
    finish_after_write: Option<bool>,
    error: Option<String>,
    record_failed: bool,
    disk_unlock: Option<disk_unlock::Setup>,
    /// The tour card's parsed illustration and the source it came from.
    tour_art: std::cell::RefCell<Option<(String, enzui_widgets::animated_svg::AnimatedSvg)>>,
    /// Theme choices still being written; Finish waits for them.
    theme_saves: usize,
    /// The stop a scale drag is over, applied on release.
    scale_drag: Option<usize>,
    scale_dragging: bool,
    provider_open: bool,
    /// The tour card shown once setup is saved.
    tutorial: Option<usize>,
    finished_skip: bool,
    content_height: f32,
    viewport: f32,
    /// Screenshot fixtures stand in for services a preview lacks.
    capture_fixture: bool,
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, fallback: T) -> T {
    tokio::task::spawn_blocking(work).await.unwrap_or(fallback)
}

impl Welcome {
    pub(crate) fn new(store: Store) -> (Self, Task<Message>) {
        let (themes, boot) = ThemeIntegration::boot_for(
            enzui_core::app_data::AppId::new(welcome::APP_ID).expect("a valid app id"),
        );
        let reopened = welcome::record_path().is_some_and(|path| welcome::completed(&path));
        let (keyboards, system_layouts) = enzimos_shell::system_settings::keyboard_layouts();
        // The Arch desktop can be installed without the optional AI packages.
        let preview = cfg!(feature = "welcome-capture");
        let local = preview || std::path::Path::new(local_ai::MODELS_TOOL).is_file();
        let accounts = preview || enzimos_shell::agent_harness::installed();
        let steps = pages::Page::list(local, accounts, false, false);
        let app = Self {
            themes,
            wizard: Wizard::new(steps.len()),
            steps,
            had_account: enzimos_shell::ai_readiness::account_set_up(),
            store: store.clone(),
            settings: Settings::default(),
            keyboards,
            system_layouts,
            keyboard_search: None,
            key_labels: shortcut_map::KeyLabels::default(),
            loaded: false,
            writes: VecDeque::new(),
            writing: false,
            dock: None,
            dock_writing: false,
            choices: Choices::default(),
            displays: None,
            changing_scale: false,
            scale: None,
            now: Instant::now(),
            ai: local && reopened && local_ai::chosen(),
            dictation: local && reopened && local_ai::dictation_chosen(),
            dictation_changed: false,
            accounts: agent_setup::State::temporary(),
            offline: false,
            memory: enzimos_shell::ai_services::read_hardware().memory_mib,
            provider: 0,
            key: Secret::default(),
            reveal: false,
            adding: false,
            added: Vec::new(),
            plan: None,
            plan_loading: false,
            ai_choice: None,
            queue_failed: false,
            finishing: false,
            finish_after_write: None,
            error: None,
            record_failed: false,
            disk_unlock: None,
            tour_art: std::cell::RefCell::new(None),
            theme_saves: 0,
            scale_drag: None,
            scale_dragging: false,
            provider_open: false,
            tutorial: None,
            finished_skip: false,
            content_height: 0.0,
            viewport: 0.0,
            capture_fixture: false,
        };
        #[cfg(feature = "welcome-capture")]
        let app = capture_fixture(app);
        let dock = read_dock(store.clone());
        let load = Task::perform(
            blocking(
                move || store.load(),
                Err(tr("welcome-could-not-read-settings").to_owned()),
            ),
            Message::Loaded,
        );
        let theme = Task::perform(
            blocking(
                || {
                    enzimos_shell::theme_store::Store::read(
                        &enzui_core::theme_file::ThemePaths::from_env(),
                    )
                    .choices()
                },
                Choices::default(),
            ),
            Message::ThemeRead,
        );
        let mut app = app;
        let plan = app.load_plan();
        let session = welcome::Session::from_environment();
        let disk_unlock = if session.installed && !session.remote {
            disk_unlock::query().map(Message::DiskUnlock)
        } else {
            Task::none()
        };
        (
            app,
            Task::batch([
                boot.map(|event| Message::Theme(Box::new(event))),
                load,
                dock,
                theme,
                disk_unlock,
                read_displays(),
                // The catalogs are fetched only once the account chooses AI.
                plan,
            ]),
        )
    }

    pub(crate) fn title(&self) -> String {
        tr("welcome-window-title").to_owned()
    }

    pub(crate) fn theme(&self) -> iced::Theme {
        self.themes.iced_theme()
    }

    pub(crate) fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            self.themes
                .subscription()
                .map(|event| Message::Theme(Box::new(event))),
            shortcut_map::key_labels_subscription().map(Message::KeyLabels),
            network_connectivity::subscription().map(Message::Network),
            iced::window::close_requests().map(|_| Message::CloseRequested),
            iced::window::events().filter_map(|(_, event)| {
                use iced::window::Event;
                matches!(event, Event::Opened { .. } | Event::Rescaled(_))
                    .then_some(Message::PlaceWindow)
            }),
            if self.scale.is_some() {
                iced::time::every(Duration::from_millis(250)).map(Message::Tick)
            } else {
                Subscription::none()
            },
        ])
    }

    fn mode(&self) -> EnzThemeMode {
        self.themes.theme().mode()
    }

    fn live(&self) -> bool {
        self.loaded && !self.finishing && !self.changing_scale
    }

    /// Applies the scale stop the slider rests on.
    fn commit_scale(&mut self) -> Task<Message> {
        let Some(index) = self.scale_drag.take() else {
            return Task::none();
        };
        match self.scale_options() {
            Some((stops, _)) if index < stops.len() => self.update(Message::Scale(stops[index])),
            _ => Task::none(),
        }
    }

    #[cfg(feature = "welcome-capture")]
    fn log_fit(&self) {
        if self.content_height > 0.0 && self.viewport > 0.0 {
            eprintln!(
                "WELCOME-FIT page={} tour={:?} content={:.0} viewport={:.0} overflow={:.0}",
                self.wizard.current(),
                self.tutorial,
                self.content_height,
                self.viewport,
                (self.content_height - self.viewport).max(0.0)
            );
        }
    }

    #[cfg(not(feature = "welcome-capture"))]
    fn log_fit(&self) {}

    fn current_choices(&self) -> Choices {
        let mut choices = self.choices;
        if let Some(scheme) = self
            .settings
            .theme_scheme
            .as_deref()
            .and_then(Scheme::from_id_str)
        {
            choices.scheme = scheme;
        }
        choices
    }

    fn change(&mut self, change: Change) -> Task<Message> {
        if let Err(error) = self.settings.preview(change.clone()) {
            self.error = Some(error);
            return Task::none();
        }
        if let Some(last) = self.writes.back()
            && last.same_key(&change)
        {
            self.writes.pop_back();
        }
        self.writes.push_back(change);
        self.write_next()
    }

    fn write_next(&mut self) -> Task<Message> {
        if self.writing {
            return Task::none();
        }
        let Some(change) = self.writes.pop_front() else {
            return Task::none();
        };
        self.writing = true;
        let store = self.store.clone();
        let fade = matches!(change, Change::Light(_) | Change::ThemeScheme(_))
            && !self.themes.theme().motion.reduced_motion;
        let compositor = fade
            .then(enzimos_shell::compositor::Compositor::from_environment)
            .and_then(Result::ok);
        Task::perform(
            async move {
                if let Some(compositor) = &compositor {
                    compositor.appearance_transition(false).await;
                }
                let saved = blocking(
                    move || store.update(change),
                    Err(tr("welcome-could-not-save").to_owned()),
                )
                .await;
                if let Some(compositor) = &compositor {
                    compositor.appearance_transition(true).await;
                }
                saved
            },
            Message::Saved,
        )
    }

    /// Whether a settings, Dock or theme change is still being written.
    fn saving(&self) -> bool {
        self.writing || !self.writes.is_empty() || self.dock_writing || self.theme_saves > 0
    }

    fn finish_pending(&mut self) -> Task<Message> {
        if self.saving() {
            return Task::none();
        }
        let Some(skip) = self.finish_after_write.take() else {
            return Task::none();
        };
        self.finishing = false;
        self.finish(skip)
    }

    fn finish(&mut self, skip: bool) -> Task<Message> {
        if self.tutorial.is_some()
            || self.finishing
            || self.changing_scale
            || (!skip && self.ai && self.plan_loading)
        {
            return Task::none();
        }
        if !skip && self.offline && (self.ai || self.dictation) {
            self.error = Some(tr("welcome-ai-offline").to_owned());
            return Task::none();
        }
        if !skip && self.ai && !matches!(self.plan, Some(Some(_))) {
            self.error = Some(tr("welcome-models-unavailable").to_owned());
            return self.load_plan();
        }
        self.finishing = true;
        self.finished_skip = skip;
        if self.saving() {
            self.finish_after_write = Some(skip);
            return Task::none();
        }
        self.error = None;
        let revert = self.scale.take().map(|pending| pending.previous);
        let items = match &self.plan {
            Some(Some(plan)) if !skip && self.ai => self.wanted(plan),
            _ => Vec::new(),
        };
        let mut services: Vec<_> = items.iter().map(|item| item.service).collect();
        services.dedup();
        let queued: Vec<_> = items.into_iter().map(|item| item.id.clone()).collect();
        let voice_only = !self.ai;
        let dictation = (!skip && (self.dictation_changed || self.ai_choice.is_some()))
            .then_some(self.dictation);
        // The Assistant answers with an account when nothing on this computer can.
        let answers = self
            .accounts
            .signed_in()
            .next()
            .filter(|_| !self.ai)
            .map(str::to_owned);
        let enrollment = if skip {
            None
        } else {
            self.disk_unlock.as_mut().and_then(disk_unlock::Setup::take)
        };
        let (choice, local) = welcome::local_choice(self.ai_choice, skip, self.queue_failed);
        let session = welcome::Session::from_environment();
        let ai = if !skip && (self.ai || self.dictation || !self.added.is_empty())
            || answers.is_some()
        {
            Ai::Configured
        } else {
            local
        };
        Task::perform(
            blocking(
                move || {
                    if let Some(previous) = revert {
                        let _ = display::restore(&previous);
                    }
                    if let Some(local_enabled) = choice
                        && session.installed
                        && !session.remote
                    {
                        local_ai::set_enabled(local_enabled).map_err(Failure::Ai)?;
                    }
                    // Settings fetches them in its own unit and shows their
                    // progress, so Welcome closes once they are queued.
                    if !queued.is_empty() {
                        welcome::queue_recommended(&welcome::settings_program(), &services)
                            .map_err(Failure::Queue)?;
                    }
                    let mut warning = None;
                    if let Some(on) = dictation
                        && session.installed
                        && !session.remote
                        && (on || local_ai::dictation_enabled())
                    {
                        // Only Voice Typing on its own needs a separate request.
                        if on && voice_only {
                            local_ai::download_streaming_speech().map_err(Failure::Queue)?;
                        }
                        if let Err(reason) = local_ai::switch_dictation(on) {
                            warning = Some(format!("{} — {reason}", tr("ai-dictation-title")));
                        }
                    }
                    if let Some(account) = answers {
                        use_account(&account);
                    }
                    if let Some(enrollment) = &enrollment {
                        disk_unlock::spawn(enrollment).map_err(Failure::DiskUnlock)?;
                    }
                    let path = welcome::record_path()
                        .ok_or_else(|| Failure::Record(tr("welcome-no-home").to_owned()))?;
                    if session.temporary || skip && welcome::completed(&path) {
                        return Ok(warning);
                    }
                    welcome::record(&path, &Completion { ai, queued })
                        .map(|()| warning)
                        .map_err(|error| Failure::Record(error.to_string()))
                },
                Err(Failure::Record(tr("welcome-could-not-save").to_owned())),
            ),
            Message::Finished,
        )
    }

    /// Whether the Assistant has an AI with what is chosen here.
    fn assistant_on(&self) -> bool {
        self.settings.assistant_enabled
            && (self.ai
                || self.had_account
                || !self.added.is_empty()
                || self.accounts.signed_in().next().is_some())
    }

    /// Lists the pages for the choices so far. A page after the accounts
    /// comes or goes only before the person got there.
    fn set_steps(&mut self) {
        let assistant = if self.page() > pages::Page::Accounts {
            self.steps.contains(&pages::Page::Assistant)
        } else {
            self.assistant_on()
        };
        let steps = pages::Page::list(
            self.steps.contains(&pages::Page::Ai),
            self.steps.contains(&pages::Page::Accounts),
            assistant,
            self.disk_unlock.is_some(),
        );
        if steps != self.steps {
            self.wizard = extended(&self.wizard, steps.len());
            self.steps = steps;
        }
    }

    /// The models of `plan` that the choices ask for.
    fn wanted<'a>(&self, plan: &'a Plan) -> Vec<&'a ai_recommended::Item> {
        plan.items
            .iter()
            .filter(|item| self.dictation || item.service != ServiceId::Transcription)
            .collect()
    }

    fn read_accounts(&mut self) -> Task<Message> {
        if self.capture_fixture || self.page() != pages::Page::Accounts {
            return Task::none();
        }
        self.accounts
            .update(agent_setup::Message::Refresh, true)
            .map(Message::Accounts)
    }

    fn load_plan(&mut self) -> Task<Message> {
        if !self.ai || self.offline || self.plan_loading || matches!(self.plan, Some(Some(_))) {
            return Task::none();
        }
        self.plan = None;
        self.plan_loading = true;
        read_plan()
    }

    pub(crate) fn update(&mut self, message: Message) -> Task<Message> {
        let task = self.handle(message);
        self.set_steps();
        task
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Theme(event) => self
                .themes
                .update(*event)
                .map(|event| Message::Theme(Box::new(event))),
            Message::KeyLabels(keys) => {
                self.key_labels = keys;
                Task::none()
            }
            Message::DiskUnlock(disk_unlock::Message::Available(available)) => {
                if available && self.disk_unlock.is_none() && !self.finishing {
                    self.disk_unlock = Some(disk_unlock::Setup::new());
                }
                Task::none()
            }
            Message::DiskUnlock(event) => {
                if let Some(setup) = &mut self.disk_unlock {
                    setup.update(event);
                }
                Task::none()
            }
            Message::Wizard(WizardEvent::Finish) => self.finish(false),
            Message::CloseRequested if self.tutorial.is_some() => iced::exit(),
            Message::Wizard(WizardEvent::Cancel) | Message::CloseRequested => self.finish(true),
            Message::Wizard(event) => {
                enzui_widgets::wizard::apply(&mut self.wizard, event);
                self.read_accounts()
            }
            Message::Loaded(Ok(settings)) => {
                self.settings = settings;
                #[cfg(feature = "welcome-capture")]
                if std::env::var("WELCOME_CAPTURE_STYLE").as_deref() == Ok("frame") {
                    self.settings.shell_style = ShellStyle::Frame;
                }
                self.loaded = true;
                Task::none()
            }
            Message::Loaded(Err(error)) | Message::Saved(Err(error)) => {
                self.writing = false;
                self.writes.clear();
                if self.finish_after_write.take().is_some() {
                    self.finishing = false;
                }
                self.error = Some(tr!("welcome-save-failed", "reason" => error));
                let store = self.store.clone();
                Task::perform(
                    blocking(
                        move || store.load(),
                        Err(tr("welcome-could-not-read-settings").to_owned()),
                    ),
                    |loaded| match loaded {
                        Ok(settings) => Message::Loaded(Ok(settings)),
                        Err(_) => Message::Loaded(Ok(Settings::default())),
                    },
                )
            }
            Message::Saved(Ok(settings)) => {
                self.writing = false;
                if self.writes.is_empty() {
                    self.settings = settings;
                    return self.finish_pending();
                }
                self.write_next()
            }
            Message::DockRead(Ok(_)) if self.capture_fixture => Task::none(),
            Message::DockRead(Ok(dock)) => {
                self.dock = dock;
                Task::none()
            }
            Message::DockRead(Err(_)) if self.capture_fixture => Task::none(),
            Message::DockRead(Err(error)) => {
                self.error = Some(error);
                Task::none()
            }
            Message::ShowDock(shown) => {
                let Some(dock) = self
                    .dock
                    .filter(|dock| dock.shown != shown && self.live() && !self.dock_writing)
                else {
                    return Task::none();
                };
                self.dock_writing = true;
                let settings = self.store.clone();
                Task::perform(
                    blocking(
                        move || {
                            PluginStore::for_settings(settings)?
                                .enable_dock(dock.digest, shown)
                                .map(DockSetting::from)
                        },
                        Err(tr("welcome-could-not-save").to_owned()),
                    ),
                    Message::DockSaved,
                )
            }
            Message::DockSaved(Ok(dock)) => {
                self.dock = Some(dock);
                self.dock_writing = false;
                self.finish_pending()
            }
            Message::DockSaved(Err(error)) => {
                self.dock = None;
                self.dock_writing = false;
                if self.finish_after_write.take().is_some() {
                    self.finishing = false;
                }
                self.error = Some(tr!("welcome-save-failed", "reason" => error));
                read_dock(self.store.clone())
            }
            Message::ThemeRead(choices) => {
                self.choices = choices;
                Task::none()
            }
            Message::Change(change) => self.change(change),
            Message::KeyboardSearch(query) => {
                self.keyboard_search = query;
                Task::none()
            }
            Message::KeyboardSelected(code) => {
                self.keyboard_search = None;
                self.change(Change::KeyboardLayouts(
                    enzimos_shell::system_settings::initial_layouts(&code),
                ))
            }
            Message::Dark(dark) => {
                self.themes.set_mode_override(Some(if dark {
                    EnzThemeMode::Dark
                } else {
                    EnzThemeMode::Light
                }));
                self.change(Change::Light(!dark))
            }
            Message::Choose(after) => {
                let before = self.current_choices();
                if before == after {
                    return Task::none();
                }
                self.theme_saves += 1;
                Task::perform(
                    blocking(
                        move || {
                            let mut store = enzimos_shell::theme_store::Store::read(
                                &enzui_core::theme_file::ThemePaths::from_env(),
                            );
                            store.stage_from(before, after);
                            store.save().map(|()| after)
                        },
                        Err(tr("welcome-could-not-save").to_owned()),
                    ),
                    Message::ThemeSaved,
                )
            }
            Message::ThemeSaved(Ok(choices)) => {
                self.theme_saves = self.theme_saves.saturating_sub(1);
                self.choices = choices;
                let previous = self.error.clone();
                let write = self.change(Change::ThemeScheme(choices.scheme.to_id_string()));
                if self.error != previous && self.finish_after_write.take().is_some() {
                    self.finishing = false;
                    return write;
                }
                Task::batch([write, self.finish_pending()])
            }
            Message::ThemeSaved(Err(error)) => {
                self.theme_saves = self.theme_saves.saturating_sub(1);
                if self.finish_after_write.take().is_some() {
                    self.finishing = false;
                }
                self.error = Some(tr!("welcome-save-failed", "reason" => error));
                Task::none()
            }
            Message::DisplaysRead(displays) => {
                self.displays = Some(displays);
                Task::none()
            }
            Message::PlaceWindow => {
                Task::batch([Task::future(place_window()).discard(), read_displays()])
            }
            Message::Scale(scale) => {
                if self.changing_scale || self.scale.is_some() {
                    return Task::none();
                }
                let Some(displays) = self.displays.clone() else {
                    return Task::none();
                };
                let previous = display::layout(&displays);
                let mut layout = previous.clone();
                let Some(primary) = layout.iter_mut().find(|change| change.enabled) else {
                    return Task::none();
                };
                if (primary.scale - scale).abs() < 1e-6 {
                    return Task::none();
                }
                primary.scale = scale;
                let sides = display::sides(&previous);
                display::pack(&mut layout, &sides);
                self.changing_scale = true;
                Task::perform(
                    async move { apply_scale(layout, false).await.map(|()| previous) },
                    Message::ScaleApplied,
                )
            }
            Message::ScaleApplied(Ok(previous)) => {
                self.changing_scale = false;
                self.now = Instant::now();
                self.scale = Some(PendingScale {
                    previous,
                    deadline: self.now + SCALE_CONFIRM,
                });
                read_displays()
            }
            Message::ScaleApplied(Err(error)) => {
                self.changing_scale = false;
                self.error = Some(tr!("welcome-save-failed", "reason" => error));
                read_displays()
            }
            Message::Tick(now) => {
                self.now = now;
                match &self.scale {
                    Some(pending) if now >= pending.deadline => self.handle(Message::RevertScale),
                    _ => Task::none(),
                }
            }
            Message::KeepScale => {
                self.scale = None;
                Task::perform(blocking(display::read, Displays::default()), |displays| {
                    let saved = display::saved(&displays, &display::layout(&displays));
                    Message::Change(Change::Displays(saved))
                })
            }
            Message::RevertScale => {
                let Some(pending) = self.scale.take() else {
                    return Task::none();
                };
                self.changing_scale = true;
                Task::perform(apply_scale(pending.previous, true), Message::Reverted)
            }
            Message::Reverted(result) => {
                self.changing_scale = false;
                if let Err(error) = result {
                    self.error = Some(tr!("welcome-save-failed", "reason" => error));
                }
                read_displays()
            }
            Message::AiEnabled(enabled) => {
                self.ai = enabled;
                self.ai_choice = Some(enabled);
                self.load_plan()
            }
            Message::Dictation(on) => {
                self.dictation = on;
                self.dictation_changed = true;
                Task::none()
            }
            Message::Accounts(message) => {
                let live = !self.finishing && !self.offline;
                let task = self.accounts.update(message, live);
                // One open form fits the page without scrolling.
                self.provider_open &= self.accounts.claude.is_none();
                task.map(Message::Accounts)
            }
            Message::Network(_) if self.capture_fixture => Task::none(),
            Message::Network(network) => {
                use network_connectivity::State;
                self.offline =
                    matches!(network.state, State::None | State::Portal | State::Limited);
                if self.offline {
                    return Task::none();
                }
                if self.error.as_deref() == Some(tr("welcome-ai-offline")) {
                    self.error = None;
                }
                self.load_plan()
            }
            Message::Provider(index) => {
                self.provider = index.min(PROVIDERS.len() - 1);
                Task::none()
            }
            Message::Key(key) => {
                self.key = key;
                Task::none()
            }
            Message::Reveal => {
                self.reveal = !self.reveal;
                Task::none()
            }
            Message::AddProvider => {
                if self.adding || self.key.0.trim().is_empty() {
                    return Task::none();
                }
                let (name, _) = PROVIDERS[self.provider];
                let Some((_, base_url)) = local_ai::PRESETS.iter().find(|(id, _)| *id == name)
                else {
                    return Task::none();
                };
                self.adding = true;
                let edit = ProviderEdit::AddOnline(Online {
                    name: name.to_owned(),
                    base_url: (*base_url).to_owned(),
                    key: Some(SecretText::new(std::mem::take(&mut self.key).0)),
                });
                Task::perform(
                    blocking(
                        move || local_ai::change_providers(&edit).map(|()| name.to_owned()),
                        Err(tr("welcome-could-not-save").to_owned()),
                    ),
                    Message::ProviderAdded,
                )
            }
            Message::ProviderAdded(result) => {
                self.adding = false;
                match result {
                    Ok(name) if !self.added.contains(&name) => self.added.push(name),
                    Ok(_) => {}
                    Err(error) => {
                        self.error = Some(tr!("welcome-save-failed", "reason" => error));
                    }
                }
                Task::none()
            }
            Message::PlanRead(plan) => {
                self.plan_loading = false;
                if plan.is_some() && self.error.as_deref() == Some(tr("welcome-models-unavailable"))
                {
                    self.error = None;
                }
                self.plan = Some(plan);
                Task::none()
            }
            Message::Finished(Ok(_)) if self.finished_skip => iced::exit(),
            Message::Finished(Ok(warning)) => {
                self.finishing = false;
                self.error = warning;
                self.tutorial = Some(self.first_card());
                self.reload_for_tour()
            }
            Message::Finished(Err(failure)) => {
                self.finishing = false;
                match failure {
                    Failure::Ai(reason) => self.error = Some(reason),
                    Failure::DiskUnlock(reason) => {
                        self.error = Some(tr!("welcome-tpm-failed", "reason" => reason));
                    }
                    Failure::Queue(reason) => {
                        self.queue_failed = true;
                        eprintln!("enzimos-welcome: could not queue model downloads: {reason}");
                        self.error = Some(tr("welcome-downloads-failed").to_owned());
                    }
                    Failure::Record(reason) => {
                        self.record_failed = true;
                        self.error = Some(tr!("welcome-record-failed", "reason" => reason));
                    }
                }
                read_displays()
            }
            Message::CloseAnyway => iced::exit(),
            Message::ScaleDragStart => {
                self.scale_dragging = true;
                Task::none()
            }
            Message::ScaleSlide(position) => {
                self.scale_drag = Some(position.round().max(0.0) as usize);
                if self.scale_dragging {
                    Task::none()
                } else {
                    self.commit_scale()
                }
            }
            Message::ScaleRelease => {
                self.scale_dragging = false;
                self.commit_scale()
            }
            Message::ProviderOpen => {
                self.provider_open = !self.provider_open;
                self.accounts.claude = None;
                Task::none()
            }
            Message::Fit(size) => {
                self.content_height = size.height;
                self.log_fit();
                Task::none()
            }
            Message::Viewport(size) => {
                self.viewport = size.height;
                self.log_fit();
                Task::none()
            }
            Message::Tour(event) => self.tour(event),
            Message::TourSettings(Ok(settings)) => {
                if !self.writing && self.writes.is_empty() {
                    self.settings = settings;
                }
                Task::none()
            }
            Message::TourSettings(Err(_)) => Task::none(),
        }
    }

    fn card<'a>(
        &self,
        id: String,
        label: String,
        selected: bool,
        content: Element<'a, Message>,
        on_press: Message,
    ) -> Element<'a, Message> {
        enz_pressable(content, on_press)
            .style(PressableStyle::Card)
            .selected(selected)
            .selectable(true)
            .aria_label(label)
            .id(id.into())
            .padding(10)
            .radius(enzui_theme::text_defaults::shape_radius(|shape| shape.card))
            .border_width(1.0)
            .width(Length::Fill)
            .enabled(self.live())
            .into_element()
    }

    /// Side by side cards of one height, whatever their captions need.
    fn level<'a, const N: usize>(cards: [Element<'a, Message>; N]) -> Element<'a, Message> {
        enzui_widgets::grid::enz_grid(N, cards.into())
            .gap(12.0)
            .stretch_cells(true)
            .stretch_rows(true)
            .into_element()
    }

    fn picture(svg_text: String, height: f32) -> Element<'static, Message> {
        svg(svg::Handle::from_memory(svg_text.into_bytes()))
            .width(Length::Fill)
            .height(height)
            .into()
    }

    fn caption(label: &str, detail: &str) -> Element<'static, Message> {
        column![
            enz_text(label.to_owned())
                .weight_rung(enzui_theme::WeightRung::Semibold)
                .full_width()
                .align(TextAlign::Center)
                .into_element(),
            enz_text(detail.to_owned())
                .size(TextSize::Footnote)
                .tone(TextTone::Muted)
                .wrap(true)
                .full_width()
                .align(TextAlign::Center)
                .into_element(),
        ]
        .spacing(2)
        .into()
    }

    fn segments<'a, T: Copy + PartialEq + 'a>(
        &self,
        id: &'static str,
        options: impl IntoIterator<Item = (T, String)>,
        selected: Option<T>,
        on_press: impl Fn(T) -> Message,
        enabled: bool,
    ) -> Element<'a, Message> {
        let buttons = options
            .into_iter()
            .enumerate()
            .map(|(index, (value, label))| {
                let chosen = selected == Some(value);
                enz_button(label, on_press(value))
                    .kind(if chosen {
                        ButtonKind::Accent
                    } else {
                        ButtonKind::Secondary
                    })
                    .selected(chosen)
                    .role(enzui_core::semantics::Role::RadioButton)
                    .id(format!("{id}-{index}").into())
                    .enabled(enabled && self.live())
                    .into_element()
            });
        row(buttons).spacing(8).wrap().into()
    }

    fn text_size_setting(&self) -> Element<'_, Message> {
        let selected = TextStep::nearest(self.settings.metrics.text);
        let index = TextStep::ALL
            .iter()
            .position(|step| *step == selected)
            .expect("the nearest text size is one of the steps");
        let thumb_width = 28.0;
        let mut samples = row![].align_y(Alignment::End);
        for (index, step) in TextStep::ALL.into_iter().enumerate() {
            if index > 0 {
                samples = samples.push(Space::new().width(Length::Fill));
            }
            samples = samples.push(
                enz_text("A")
                    .size_px(f32::from(step.px()))
                    .width(thumb_width)
                    .align(TextAlign::Center)
                    .tone(if selected == step {
                        TextTone::Default
                    } else {
                        TextTone::Muted
                    }),
            );
        }
        let slider = enz_slider(
            0.0..=(TextStep::ALL.len() - 1) as f32,
            index as f32,
            |value| {
                Message::Change(Change::Metric(
                    Metric::Text,
                    TextStep::ALL[value as usize].px(),
                ))
            },
        )
        .step(1.0)
        .thumb_width(thumb_width)
        .aria_label(tr("welcome-text-size"))
        .value_format(|value| TextStep::ALL[value as usize].description().to_owned())
        .id_prefix("welcome-text")
        .enabled(self.live());
        column![samples, slider].spacing(4).into()
    }

    /// A compact Keep/Revert strip under the scale choices while a new scale awaits confirmation.
    fn scale_confirmation(&self, pending: &PendingScale) -> Element<'_, Message> {
        let left = pending
            .deadline
            .saturating_duration_since(self.now)
            .as_secs()
            + 1;
        let palette = self.themes.theme().palette.clone();
        let radius = enzui_theme::text_defaults::shape_radius(|shape| shape.card);
        container(
            row![
                enzui_widgets::enz_icon("zoom-in").size(16.0).into_element(),
                enz_text(tr("welcome-scale-confirm"))
                    .weight_rung(enzui_theme::WeightRung::Semibold)
                    .into_element(),
                enz_text(tr!("welcome-scale-countdown", "seconds" => left.to_string()))
                    .tone(TextTone::Muted)
                    .into_element(),
                Space::new().width(Length::Fill),
                enz_button(tr("welcome-revert"), Message::RevertScale)
                    .kind(ButtonKind::Secondary)
                    .size(enzui_widgets::button::ButtonSize::Sm)
                    .id("welcome-scale-revert".into()),
                enz_button(tr("welcome-keep"), Message::KeepScale)
                    .kind(ButtonKind::Accent)
                    .size(enzui_widgets::button::ButtonSize::Sm)
                    .id("welcome-scale-keep".into()),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([6, 10])
        .style(move |_| container::Style {
            background: Some(palette.accent.scale_alpha(0.10).into()),
            border: iced::Border {
                color: palette.accent.scale_alpha(0.45),
                width: 1.0,
                radius: radius.into(),
            },
            ..Default::default()
        })
        .into()
    }

    fn shortcut(&self, id: &str) -> Option<&str> {
        let action = shortcut_map::action(id)?;
        let chord = shortcut_map::chord(action, &self.settings.compositor.shortcuts);
        (!chord.is_empty()).then_some(chord)
    }

    fn keyboard_picker(&self) -> Element<'_, Message> {
        let localize = enzimos_shell::osk_letters::layout_name_translator();
        let mut current = self.settings.compositor.layouts();
        if current.is_empty() {
            current.extend(self.system_layouts.iter().map(String::as_str));
        }
        let mut names = current
            .iter()
            .map(|code| {
                self.keyboards
                    .iter()
                    .find(|(id, _)| id == code)
                    .map_or_else(|| code.to_string(), |(_, label)| localize(label).to_owned())
            })
            .collect::<Vec<_>>()
            .join(" · ");
        if current.len() > 1 {
            let switch = enzimos_shell::desktop_preferences::LayoutSwitch::from_value(
                self.settings.compositor.layout_switch.into(),
            );
            use std::fmt::Write as _;
            write!(names, "  ({})", switch.label()).expect("write layout shortcut");
        }
        let Some(query) = &self.keyboard_search else {
            return enz_preferences_row(tr("shell-layouts"))
                .icon("keyboard")
                .action(names, Message::KeyboardSearch(Some(String::new())))
                .into_element();
        };
        let needle = query.trim().to_lowercase();
        let choices = self
            .keyboards
            .iter()
            .filter(|(code, label)| {
                enzimos_shell::system_settings::layout_matches(
                    code,
                    label,
                    localize(label),
                    &needle,
                )
            })
            .map(|(code, label)| {
                enz_button(
                    localize(label).to_owned(),
                    Message::KeyboardSelected(code.clone()),
                )
                .kind(ButtonKind::Plain)
                .id(format!("welcome-layout-{code}").into())
                .into_element()
            });
        column![
            row![
                enzui_widgets::search_field::enz_search_field(query, |q| Message::KeyboardSearch(
                    Some(q)
                ))
                .placeholder(tr("shell-search-by-language-or-country"))
                .into_element(),
                enz_button(tr("shell-cancel"), Message::KeyboardSearch(None))
                    .kind(ButtonKind::Plain)
                    .into_element()
            ]
            .spacing(8),
            enz_scroll_view(column(choices))
                .height(Length::Fixed(220.0))
                .into_element()
        ]
        .spacing(8)
        .into()
    }

    fn provider_setting(&self) -> Element<'_, Message> {
        let presets = self.segments(
            "welcome-provider",
            PROVIDERS
                .iter()
                .enumerate()
                .map(|(index, (_, label))| (index, (*label).to_owned())),
            Some(self.provider),
            Message::Provider,
            !self.adding,
        );
        let key = enz_secure_field(
            &self.key.0,
            |text| Message::Key(Secret(text)),
            self.reveal,
            Message::Reveal,
        )
        .label(tr("welcome-provider-key"))
        .aria_label(
            tr!("welcome-provider-key-for", "name" => PROVIDERS[self.provider].1.to_owned()),
        )
        .id_prefix("welcome-provider-key")
        .enabled(!self.adding && !self.finishing)
        .on_submit(Message::AddProvider)
        .into_element();
        let add = enz_button(
            tr(if self.adding {
                "welcome-provider-adding"
            } else {
                "welcome-provider-add"
            }),
            Message::AddProvider,
        )
        .icon("plus")
        .enabled(!self.adding && !self.finishing && !self.key.0.trim().is_empty())
        .into_element();
        column![
            presets,
            row![container(key).width(Length::Fill), add]
                .spacing(8)
                .align_y(Alignment::End),
        ]
        .spacing(10)
        .into()
    }
}

/// Lets the Assistant answer with `account`, unless the person chose another AI.
fn use_account(account: &str) {
    use enzimos_shell::agent_harness;
    let config = agent_harness::load().ok().flatten().unwrap_or_default();
    if agent_harness::summary(&config).provider == "local"
        && let Err(error) = agent_harness::use_provider(account)
    {
        eprintln!("enzimos-welcome: the Assistant keeps its AI: {error}");
    }
}

/// A row of Welcome's download summary.
struct DownloadGroup {
    title: &'static str,
    icon: &'static str,
    models: String,
    bytes: u64,
}

/// Chat, then speech, then every smaller service model in one row.
fn download_groups(items: &[&ai_recommended::Item]) -> Vec<DownloadGroup> {
    let mut groups: Vec<DownloadGroup> = Vec::new();
    for item in items {
        let (title, icon) = match item.service {
            ServiceId::Chat | ServiceId::Writing => ("welcome-downloads-chat", "ai.assistant"),
            ServiceId::Transcription => ("welcome-downloads-voice", "mic"),
            _ => ("welcome-downloads-tools", "image"),
        };
        let group = match groups.iter_mut().position(|group| group.title == title) {
            Some(index) => &mut groups[index],
            None => {
                groups.push(DownloadGroup {
                    title,
                    icon,
                    models: String::new(),
                    bytes: 0,
                });
                groups.last_mut().expect("just pushed")
            }
        };
        group.bytes += item.bytes;
        let name = match item.service {
            service if title == "welcome-downloads-tools" => tr(service.title_key()).to_owned(),
            // The voice detector only supports Streaming English.
            _ if item.id == local_ai::STREAMING_ASSETS[1] => continue,
            _ => item.title.clone(),
        };
        if !group.models.is_empty() {
            group.models.push_str(", ");
        }
        group.models.push_str(&name);
    }
    groups
}

/// Screenshot state: a start page or tour card, AI on with sample downloads,
/// the Dock at its default and Disk unlock with its PIN fields.
#[cfg(feature = "welcome-capture")]
fn capture_fixture(mut app: Welcome) -> Welcome {
    use enzimos_shell::ai_recommended::{Item, Source};
    let number = |name: &str| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
    };
    let set = |name: &str| std::env::var_os(name).is_some();
    app.capture_fixture = true;
    let mut setup = disk_unlock::Setup::new();
    setup.show_pin();
    app.disk_unlock = Some(setup);
    app.ai = !set("WELCOME_CAPTURE_NO_AI");
    app.set_steps();
    for _ in 0..number("WELCOME_CAPTURE_PAGE").unwrap_or(0) {
        app.wizard.advance();
    }
    app.tutorial = number("WELCOME_CAPTURE_TOUR");
    app.provider_open = set("WELCOME_CAPTURE_PROVIDER");
    app.accounts.claude = set("WELCOME_CAPTURE_CLAUDE").then_some(0);
    app.offline = set("WELCOME_CAPTURE_OFFLINE");
    app.dictation = set("WELCOME_CAPTURE_DICTATION");
    app.ai_choice = Some(app.ai);
    let item = |id: &str, title: &str, mb: u64, service| Item {
        id: id.into(),
        title: title.into(),
        bytes: mb * 1_000_000,
        source: Source::Catalog,
        service,
    };
    app.plan = Some(Some(Plan {
        items: vec![
            item("lfm3-vl-2b", "LFM3 VL 2B", 1_640, ServiceId::Chat),
            item(
                "whisper-small",
                "Whisper Small",
                488,
                ServiceId::Transcription,
            ),
            item("ocr", "Text recognition", 96, ServiceId::Ocr),
            item("labels", "Photo labels", 154, ServiceId::Labels),
            item(
                "background",
                "Background removal",
                176,
                ServiceId::BackgroundRemoval,
            ),
        ],
        retry_welcome: false,
    }));
    app.dock = Some(DockSetting {
        digest: [0; 32],
        shown: std::env::var("WELCOME_CAPTURE_DOCK").as_deref() != Ok("off"),
    });
    app
}

fn read_plan() -> Task<Message> {
    Task::perform(blocking(ai_recommended::read, None), Message::PlanRead)
}

/// The same position in a wizard with `steps` pages.
fn extended(wizard: &Wizard, steps: usize) -> Wizard {
    let mut next = Wizard::new(steps);
    let reached = (0..wizard.steps())
        .take_while(|step| wizard.is_reached(*step))
        .count();
    for _ in 1..reached {
        next.advance();
    }
    while next.current() > wizard.current() {
        next.back();
    }
    next
}

async fn place_window() {
    if let Ok(compositor) = enzimos_shell::compositor::Compositor::from_environment() {
        compositor.place_welcome(None).await;
    }
}

async fn apply_scale(layout: Vec<display::Change>, revert: bool) -> Result<(), String> {
    let compositor = enzimos_shell::compositor::Compositor::from_environment().ok();
    if let Some(compositor) = &compositor {
        for change in layout.iter().filter(|change| change.enabled) {
            compositor
                .place_welcome(Some((&change.output, change.scale)))
                .await;
        }
        compositor.hide_chrome_for_rescale().await;
    }
    let applied = blocking(
        move || {
            if revert {
                display::restore(&layout)
            } else {
                display::apply(&layout)
            }
        },
        Err(tr("welcome-could-not-save").to_owned()),
    )
    .await;
    if let Some(compositor) = &compositor {
        compositor.place_welcome(None).await;
        compositor.rescale_finished().await;
    }
    applied
}

fn read_displays() -> Task<Message> {
    Task::perform(
        blocking(display::read, Displays::default()),
        Message::DisplaysRead,
    )
}

fn read_dock(settings: Store) -> Task<Message> {
    Task::perform(
        blocking(
            move || {
                let store = PluginStore::for_settings(settings)?;
                if runtime_available() {
                    store.initialize_defaults()?;
                }
                store.bundled_dock().map(|dock| dock.map(DockSetting::from))
            },
            Err(tr("welcome-could-not-read-settings").to_owned()),
        ),
        Message::DockRead,
    )
}

pub(crate) fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [argument, mode] = args.as_slice()
        && argument == disk_unlock::ENROLL_ARGUMENT
    {
        return disk_unlock::helper_main(mode);
    }
    let launch = Launch::from_args(std::env::args().skip(1));
    let completed = welcome::record_path().is_some_and(|path| welcome::completed(&path));
    let session = welcome::Session::from_environment();
    if launch == Launch::FirstLogin
        && completed
        && session.installed
        && !session.remote
        && disk_unlock::pending()
    {
        return disk_unlock::resume_main();
    }
    if !welcome::opens(launch, session, completed) {
        return std::process::ExitCode::SUCCESS;
    }
    let Some(store) = Store::from_environment() else {
        eprintln!("enzimos-welcome: no shell settings directory is configured");
        return std::process::ExitCode::from(2);
    };
    use enzui_widgets::app_shell::DesktopApplicationIdentity;
    let identity = DesktopApplicationIdentity::new(welcome::APP_ID).expect("a valid app id");
    let window = identity.apply_to_window_settings(iced::window::Settings {
        size: iced::Size::new(760.0, 680.0),
        min_size: Some(iced::Size::new(360.0, 320.0)),
        exit_on_close_request: false,
        ..identity.window_settings(ShellLayout::TitlebarContent)
    });
    let boot = move || Welcome::new(store.clone());
    match enzui_widgets::app_setup::run_with_services(
        iced::application(boot, Welcome::update, Welcome::view)
            .title(Welcome::title)
            .window(window)
            .theme(Welcome::theme)
            .subscription(Welcome::subscription),
        enzui_widgets::app_setup::AppServices::default()
            .localizer(enzimos_shell::i18n::localizer().clone()),
    ) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("enzimos-welcome: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
