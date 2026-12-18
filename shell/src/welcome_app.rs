//! First-login setup and a guide to the desktop’s keyboard shortcuts.

#[path = "welcome_disk_unlock.rs"]
mod disk_unlock;
#[path = "settings_preview_scene.rs"]
mod scene;
#[path = "theme_preview.rs"]
mod theme_preview;

use enzui_core::semantics::{Role, Semantics};
use enzui_core::theme_file::integration::{ThemeEvent, ThemeIntegration};
use enzui_core::wizard::Wizard;
use enzimos_shell::ai_recommended::{self, Plan};
use enzimos_shell::ai_services::ServiceId;
use enzimos_shell::i18n::tr;
use enzimos_shell::local_ai::{self, Online, ProviderEdit};
use enzimos_shell::plugins::{
    store::{Record as PluginRecord, Store as PluginStore},
    worker::runtime_available,
};
use enzimos_shell::settings::{BarEdge, Change, Metric, Settings, Store, TextStep};
use enzimos_shell::shell_style::ShellStyle;
use enzimos_shell::shortcut_map;
use enzimos_shell::system_settings::display::{self, Displays, SCALES, supports_scale};
use enzimos_shell::theme_palette::{self, PRESETS, Scheme, Seed, Style};
use enzimos_shell::theme_presets::Choices;
use enzimos_shell::tr;
use enzimos_shell::welcome::{self, Ai, Completion, Launch};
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
    view_switcher::{SwitcherPage, enz_view_switcher},
    wizard::WizardEvent,
};
use iced::widget::{Space, column, container, responsive, row, svg};
use iced::{Alignment, Element, Length, Subscription, Task};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const DESKTOP: usize = 0;
const APPEARANCE: usize = 1;
const WINDOWS: usize = 2;
const AI: usize = 3;
const DISK_UNLOCK: usize = 5;
const STEPS: usize = 5;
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
    Provider(usize),
    Key(Secret),
    Reveal,
    AddProvider,
    ProviderAdded(Result<String, String>),
    /// The suggested models still missing; `None` without a catalog.
    PlanRead(Option<Plan>),
    Finished(Result<(), Failure>),
    CloseAnyway,
    CloseRequested,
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
        let app = Self {
            themes,
            wizard: Wizard::new(STEPS),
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
            ai: reopened && local_ai::enabled(),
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
        };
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
        let ai = app.ai;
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
                if ai { read_plan() } else { Task::none() },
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

    fn finish_pending(&mut self) -> Task<Message> {
        if self.writing || !self.writes.is_empty() || self.dock_writing {
            return Task::none();
        }
        let Some(skip) = self.finish_after_write.take() else {
            return Task::none();
        };
        self.finishing = false;
        self.finish(skip)
    }

    fn finish(&mut self, skip: bool) -> Task<Message> {
        if self.finishing || self.changing_scale || (!skip && self.ai && self.plan_loading) {
            return Task::none();
        }
        self.finishing = true;
        if self.writing || self.dock_writing {
            self.finish_after_write = Some(skip);
            return Task::none();
        }
        self.error = None;
        let revert = self.scale.take().map(|pending| pending.previous);
        let queued = match &self.plan {
            Some(Some(plan)) if !skip && self.ai => plan.ids(),
            _ => Vec::new(),
        };
        let enrollment = if skip {
            None
        } else {
            self.disk_unlock.as_mut().and_then(disk_unlock::Setup::take)
        };
        let (choice, local) = welcome::local_choice(self.ai_choice, skip, self.queue_failed);
        let session = welcome::Session::from_environment();
        let ai = if !skip && (self.ai || !self.added.is_empty()) {
            Ai::Configured
        } else {
            local
        };
        Task::perform(
            blocking(
                move || {
                    if let Some(previous) = revert {
                        let _ = display::apply(&previous);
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
                        welcome::queue_recommended(&welcome::settings_program())
                            .map_err(Failure::Queue)?;
                    }
                    if let Some(enrollment) = &enrollment {
                        disk_unlock::spawn(enrollment).map_err(Failure::DiskUnlock)?;
                    }
                    let path = welcome::record_path()
                        .ok_or_else(|| Failure::Record(tr("welcome-no-home").to_owned()))?;
                    if skip && welcome::completed(&path) {
                        return Ok(());
                    }
                    welcome::record(&path, &Completion { ai, queued })
                        .map_err(|error| Failure::Record(error.to_string()))
                },
                Err(Failure::Record(tr("welcome-could-not-save").to_owned())),
            ),
            Message::Finished,
        )
    }

    pub(crate) fn update(&mut self, message: Message) -> Task<Message> {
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
                    self.wizard = extended(&self.wizard, STEPS + 1);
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
            Message::Wizard(WizardEvent::Cancel) | Message::CloseRequested => self.finish(true),
            Message::Wizard(event) => {
                enzui_widgets::wizard::apply(&mut self.wizard, event);
                Task::none()
            }
            Message::Loaded(Ok(settings)) => {
                self.settings = settings;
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
            Message::DockRead(Ok(dock)) => {
                self.dock = dock;
                Task::none()
            }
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
                self.choices = choices;
                self.change(Change::ThemeScheme(choices.scheme.to_id_string()))
            }
            Message::ThemeSaved(Err(error)) => {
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
                    async move { apply_scale(layout).await.map(|()| previous) },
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
                    Some(pending) if now >= pending.deadline => self.update(Message::RevertScale),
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
                Task::perform(apply_scale(pending.previous), Message::Reverted)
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
                if enabled && !self.plan_loading && !matches!(self.plan, Some(Some(_))) {
                    self.plan_loading = true;
                    return read_plan();
                }
                Task::none()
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
                    key: Some(std::mem::take(&mut self.key).0),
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
                self.plan = Some(plan);
                Task::none()
            }
            Message::Finished(Ok(())) => iced::exit(),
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
        }
    }

    pub(crate) fn view(&self) -> Element<'_, Message> {
        enz_app_shell(move || self.body())
            .layout(ShellLayout::TitlebarContent)
            .titlebar(move || {
                enz_title_bar()
                    .center(self.progress_indicator())
                    .show_close(false)
                    .id("welcome-titlebar")
                    .into_element()
            })
            .into_element()
    }

    fn progress_indicator(&self) -> Element<'_, Message> {
        let steps = [
            ("desktop", tr("welcome-step-desktop")),
            ("appearance", tr("welcome-step-appearance")),
            ("windows", tr("welcome-step-windows")),
            ("ai", tr("welcome-step-ai")),
            ("shortcuts", tr("welcome-step-shortcuts")),
            ("disk-unlock", tr("welcome-step-disk-unlock")),
        ];
        let current = self.wizard.current();
        let pages = steps
            .into_iter()
            .take(self.wizard.steps())
            .enumerate()
            .map(|(index, (id, label))| {
                SwitcherPage::new(id, label).with_enabled(self.wizard.is_reached(index))
            })
            .collect();
        enz_view_switcher(pages, current, |step| {
            Message::Wizard(WizardEvent::GoTo(step))
        })
        .aria_label(enzui_core::localized!(
            "enzui-wizard-step",
            "current" => (current + 1).to_string(),
            "total" => self.wizard.steps().to_string()
        ))
        .scrollable(true)
        .tab_id_prefix("welcome-progress")
        .into_element()
    }

    fn body(&self) -> Element<'_, Message> {
        let spacing = self.themes.theme().spacing;
        let current = self.wizard.current();
        let page = column![
            self.heading(),
            match current {
                DESKTOP => self.desktop_page(),
                APPEARANCE => self.appearance_page(),
                WINDOWS => self.windows_page(),
                AI => self.ai_page(),
                DISK_UNLOCK => self.disk_unlock.as_ref().map_or_else(
                    || self.shortcuts_page(),
                    |setup| setup.view(self.live()).map(Message::DiskUnlock),
                ),
                _ => self.shortcuts_page(),
            }
        ]
        .spacing(24);
        let scrolled = enz_scroll_view(
            container(
                container(page).width(Length::Fill.max(enzui_theme::text_scale::ui_px(720.0))),
            )
            .center_x(Length::Fill),
        )
        .height(Length::Fill)
        .into_element();
        let mut content = column![scrolled].spacing(spacing.space4);
        if let Some(error) = &self.error {
            let mut banner = enz_banner(error.clone()).tone(BannerTone::Danger);
            if self.record_failed {
                banner = banner
                    .action_text(tr("welcome-close-anyway"))
                    .on_action(Message::CloseAnyway);
            }
            content = content.push(banner);
        }
        let (label, event) = if self.wizard.is_last() {
            (
                enzui_core::localized!("enzui-wizard-finish"),
                WizardEvent::Finish,
            )
        } else {
            (
                enzui_core::localized!("enzui-wizard-next"),
                WizardEvent::Next,
            )
        };
        let footer = row![
            enz_button(
                enzui_core::localized!("enzui-wizard-cancel"),
                Message::Wizard(WizardEvent::Cancel),
            )
            .kind(ButtonKind::Quiet)
            .id("welcome-cancel".into()),
            Space::new().width(Length::Fill),
            enz_button(
                enzui_core::localized!("enzui-wizard-back"),
                Message::Wizard(WizardEvent::Back),
            )
            .kind(ButtonKind::Secondary)
            .id("welcome-back".into())
            .enabled(self.wizard.can_go_back()),
            enz_button(label, Message::Wizard(event))
                .kind(ButtonKind::Accent)
                .id("welcome-forward".into())
                .enabled(
                    self.live()
                        && self.scale.is_none()
                        && !self.adding
                        && !(self.wizard.is_last() && self.ai && self.plan_loading)
                        && !(self.wizard.is_last()
                            && self
                                .disk_unlock
                                .as_ref()
                                .is_some_and(|setup| !setup.ready()))
                ),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        let wizard = column![
            fade_on_change(current, content.height(Length::Fill)),
            footer,
        ]
        .spacing(16);
        container(container(wizard).width(Length::Fill.max(enzui_theme::text_scale::ui_px(880.0))))
            .center_x(Length::Fill)
            .padding(spacing.space6)
            .height(Length::Fill)
            .into()
    }

    fn heading(&self) -> Element<'_, Message> {
        let (title, subtitle) = match self.wizard.current() {
            DESKTOP => ("welcome-title", "welcome-subtitle"),
            APPEARANCE => ("welcome-appearance-title", "welcome-appearance-subtitle"),
            WINDOWS => ("welcome-windows-title", "welcome-windows-subtitle"),
            AI => ("welcome-ai-title", "welcome-ai-subtitle"),
            DISK_UNLOCK if self.disk_unlock.is_some() => {
                ("welcome-tpm-title", "welcome-tpm-subtitle")
            }
            _ => ("welcome-shortcuts-title", "welcome-shortcuts-subtitle"),
        };
        row![
            enzimos_shell::brand::mark(40.0).into_element(),
            column![
                enz_text(tr(title)).size(TextSize::Title2).into_element(),
                enz_text(tr(subtitle))
                    .tone(TextTone::Muted)
                    .wrap(true)
                    .into_element(),
            ]
            .spacing(4),
        ]
        .spacing(16)
        .align_y(Alignment::Center)
        .into()
    }

    fn section<'a>(
        &self,
        title: &'static str,
        content: impl Into<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        column![
            enz_text(tr(title)).size(TextSize::Headline).into_element(),
            content.into(),
        ]
        .spacing(10)
        .into()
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

    fn desktop_page(&self) -> Element<'_, Message> {
        let palette = self.themes.theme().palette.clone();
        let current = self.settings.shell_style;
        let settings = &self.settings;
        let styles = responsive(move |size| -> Element<'_, Message> {
            let cards = [ShellStyle::Frame, ShellStyle::Islands].map(|style| {
                let description = match style {
                    ShellStyle::Frame => tr("shell-a-continuous-edge-with-joined-panels"),
                    ShellStyle::Islands => tr("shell-floating-pills-separate-or-connected"),
                };
                self.card(
                    format!("welcome-style-{}", style.key()),
                    style.label().to_owned(),
                    style == current,
                    column![
                        Self::picture(
                            scene::desktop(settings, &palette, style, false, false),
                            150.0,
                        ),
                        Self::caption(style.label(), description),
                    ]
                    .spacing(8)
                    .into(),
                    Message::Change(Change::ShellStyle(style)),
                )
            });
            if size.width >= 480.0 {
                row(cards).spacing(12).into()
            } else {
                column(cards).spacing(12).into()
            }
        });
        let dock_shown = self.dock.is_some_and(|dock| dock.shown);
        let dock = enz_preferences_row(tr("welcome-show-dock"))
            .switch(dock_shown, Message::ShowDock)
            .enabled(
                self.live()
                    && self.dock.is_some()
                    && !self.dock_writing
                    && (dock_shown || runtime_available()),
            )
            .id_prefix("welcome-dock")
            .into_element();
        let mut body = column![
            self.scale_setting(),
            enz_preferences_row(tr("shell-rounded-screen-corners"))
                .subtitle(tr("shell-welcome-screen-corners"))
                .switch(self.settings.compositor.rounded_screen_corners, |on| {
                    Message::Change(Change::Display(
                        enzimos_shell::desktop_preferences::DisplayChange::RoundedCorners(on),
                    ))
                })
                .enabled(self.live())
                .id_prefix("welcome-rounded-corners")
                .into_element(),
            self.section("welcome-layout", styles),
            dock,
        ]
        .spacing(24);
        if current == ShellStyle::Islands {
            body = body.push(
                enz_preferences_row(tr("welcome-connected-islands"))
                    .subtitle(tr("welcome-connected-islands-description"))
                    .icon("link")
                    .switch(self.settings.islands.joined_bar, |joined| {
                        Message::Change(Change::IslandsJoinedBar(joined))
                    })
                    .enabled(self.live())
                    .id_prefix("welcome-joined-bar")
                    .into_element(),
            );
        }
        let bar_position = tr("welcome-bar-position");
        let bar_switcher = enz_view_switcher(
            vec![
                SwitcherPage::new("top", BarEdge::Top.label()),
                SwitcherPage::new("bottom", BarEdge::Bottom.label()),
            ],
            usize::from(self.settings.bar == BarEdge::Bottom),
            |index| Message::Change(Change::Bar(BarEdge::ALL[index])),
        )
        .aria_label(bar_position)
        .tab_id_prefix("welcome-bar")
        .enabled(self.live());
        body.push(
            enz_preferences_row(bar_position)
                .control(bar_switcher)
                .enabled(self.live())
                .into_element(),
        )
        .into()
    }

    fn appearance_page(&self) -> Element<'_, Message> {
        let choices = self.current_choices();
        let dark = self.mode() == EnzThemeMode::Dark;
        let modes = [false, true].map(|is_dark| {
            let mode = if is_dark {
                EnzThemeMode::Dark
            } else {
                EnzThemeMode::Light
            };
            let label = tr(if is_dark {
                "welcome-dark"
            } else {
                "welcome-light"
            });
            self.card(
                format!("welcome-mode-{}", if is_dark { "dark" } else { "light" }),
                label.to_owned(),
                dark == is_dark,
                column![
                    Self::picture(theme_preview::card(choices, mode, mode), 120.0),
                    enz_text(label)
                        .weight_rung(enzui_theme::WeightRung::Semibold)
                        .into_element(),
                ]
                .spacing(8)
                .align_x(Alignment::Center)
                .into(),
                Message::Dark(is_dark),
            )
        });
        let mut swatches = row![].spacing(10).align_y(Alignment::Center);
        for (name, hex) in PRESETS {
            let color = theme_palette::rgb(hex);
            let seed = if hex == 0x0a84ff {
                Seed::Default
            } else {
                Seed::Color(color)
            };
            let selected = choices.scheme.seed == seed
                || (hex == 0x0a84ff && choices.scheme.seed == Seed::Color(color));
            swatches = swatches.push(
                enz_color_swatch(
                    color,
                    Message::Choose(Choices {
                        scheme: Scheme {
                            seed,
                            ..choices.scheme
                        },
                        ..choices
                    }),
                )
                .size(30.0)
                .radius(15.0)
                .selected(selected)
                .aria_label(name)
                .id_prefix(format!("welcome-accent-{}", name.to_lowercase()))
                .enabled(self.live())
                .into_element(),
            );
        }
        let mode = self.mode();
        let styles = Style::ALL.map(|style| {
            let scheme = Scheme {
                style,
                ..choices.scheme
            };
            self.card(
                format!("welcome-tone-{}", style.id_str()),
                tr!("shell-style-2", "arg0" => style.label().to_owned()),
                choices.scheme.style == style,
                column![
                    Self::picture(
                        theme_preview::tile(scheme, mode, choices.corners.rungs()[3]),
                        theme_preview::TILE_HEIGHT * 0.75,
                    ),
                    enz_text(style.label())
                        .weight_rung(enzui_theme::WeightRung::Semibold)
                        .into_element(),
                ]
                .spacing(6)
                .align_x(Alignment::Center)
                .into(),
                Message::Choose(Choices { scheme, ..choices }),
            )
        });
        let style_description = match choices.scheme.style {
            Style::Neutral => {
                tr("shell-quiet-grey-surfaces-the-colour-marks-buttons-selection-and-focus")
            }
            Style::Tinted => tr("shell-surfaces-and-lines-take-a-soft-wash-of-the-colour"),
            Style::Vibrant => tr("shell-rich-colourful-surfaces-and-a-saturated-accent"),
            Style::Contrast => {
                tr("shell-deeper-surfaces-brighter-text-and-stronger-lines-in-the-colour")
            }
        };
        column![
            self.section("welcome-mode", row(modes).spacing(12)),
            self.section("welcome-accent", swatches.wrap()),
            self.section(
                "welcome-tone",
                column![
                    row(styles).spacing(8),
                    enz_text(style_description)
                        .tone(TextTone::Muted)
                        .wrap(true)
                        .into_element(),
                ]
                .spacing(8),
            ),
            self.section("welcome-text-size", self.text_size_setting()),
        ]
        .spacing(24)
        .into()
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

    fn scale_setting(&self) -> Element<'_, Message> {
        let primary = self
            .displays
            .as_ref()
            .filter(|displays| displays.supported)
            .and_then(|displays| displays.outputs.iter().find(|output| output.enabled))
            .and_then(|output| Some((output.current_mode()?, output.scale)));
        let Some((mode, current)) = primary else {
            return self.section(
                "welcome-scale",
                enz_text(tr("welcome-scale-unavailable"))
                    .tone(TextTone::Muted)
                    .wrap(true)
                    .into_element(),
            );
        };
        let options = SCALES
            .into_iter()
            .filter(|&scale| {
                (scale - current).abs() < 1e-6 || (scale >= 1.0 && supports_scale(mode, scale))
            })
            .map(|scale| (scale, format!("{:.0}%", scale * 100.0)));
        let chosen = SCALES
            .into_iter()
            .find(|scale| (scale - current).abs() < 1e-6);
        let choices = self.segments(
            "welcome-scale",
            options,
            chosen,
            Message::Scale,
            self.scale.is_none(),
        );
        let mut body = column![choices].spacing(10);
        if let Some(pending) = &self.scale {
            body = body.push(self.scale_confirmation(pending));
        }
        self.section("welcome-scale", body)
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

    fn windows_page(&self) -> Element<'_, Message> {
        let current = self.settings.tiling.unwrap_or(false);
        let palette = &self.themes.theme().palette;
        let settings = &self.settings;
        let cards = responsive(move |size| -> Element<'_, Message> {
            let cards = [true, false].map(|tiled| {
                let (id, title, detail) = if tiled {
                    ("tiled", tr("welcome-tiled"), tr("welcome-tiled-detail"))
                } else {
                    (
                        "floating",
                        tr("welcome-floating"),
                        tr("welcome-floating-detail"),
                    )
                };
                self.card(
                    format!("welcome-windows-{id}"),
                    format!("{title}. {detail}"),
                    tiled == current,
                    column![
                        Self::picture(
                            scene::desktop(settings, palette, settings.shell_style, tiled, false),
                            126.0,
                        ),
                        Self::caption(title, detail),
                    ]
                    .spacing(8)
                    .into(),
                    Message::Change(Change::Tiling(tiled)),
                )
            });
            if size.width >= enzui_theme::text_scale::ui_px(448.0) {
                row(cards).spacing(12).into()
            } else {
                column(cards).spacing(12).into()
            }
        });
        let help = self.shortcut("desktop-layout").map_or_else(
            || tr("welcome-windows-change").to_owned(),
            |chord| tr!("welcome-windows-change-key", "shortcut" => self.key_labels.badge(chord)),
        );
        column![
            cards,
            enz_text(help)
                .tone(TextTone::Muted)
                .wrap(true)
                .into_element(),
        ]
        .spacing(18)
        .into()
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
            names.push_str(&format!("  ({})", switch.label()));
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

    fn shortcuts_page(&self) -> Element<'_, Message> {
        let bindings = shortcut_map::important(&self.settings.compositor);
        let rows = column(bindings.into_iter().map(|binding| {
            let caps = self.key_labels.caps(&binding.chord);
            let badge = caps.join(" + ");
            let keys = row(caps
                .into_iter()
                .map(|key| enz_key_badge(key).into_element()))
            .spacing(4)
            .wrap();
            row![
                enz_text(binding.name)
                    .wrap(true)
                    .full_width()
                    .into_element(),
                SemanticsContainer::leaf(keys, Semantics::new(Role::Label).label(badge)),
            ]
            .spacing(16)
            .align_y(Alignment::Center)
            .padding([4, 0])
            .into()
        }))
        .spacing(4);
        let note = self.shortcut("shortcuts").map_or_else(
            || tr("welcome-shortcuts-settings").to_owned(),
            |chord| tr!("welcome-shortcuts-overlay", "shortcut" => self.key_labels.badge(chord)),
        );
        column![
            self.keyboard_picker(),
            rows,
            enz_text(note)
                .tone(TextTone::Muted)
                .wrap(true)
                .into_element(),
        ]
        .spacing(18)
        .into()
    }

    fn ai_page(&self) -> Element<'_, Message> {
        let enable = enz_preferences_row(tr("welcome-ai-enable"))
            .subtitle(tr("welcome-ai-enable-description"))
            .icon("ai.assistant")
            .switch(self.ai, Message::AiEnabled)
            .enabled(!self.finishing)
            .id_prefix("welcome-ai")
            .into_element();
        let mut content = column![enable].spacing(24);
        if self.ai {
            content = content.push(self.downloads());
        }
        content
            .push(self.section("welcome-provider", self.provider_setting()))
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
        .id("welcome-provider-add".into())
        .into_element();
        let mut body = column![
            enz_text(tr("welcome-provider-description"))
                .tone(TextTone::Muted)
                .wrap(true)
                .into_element(),
            presets,
            row![container(key).width(Length::Fill), add]
                .spacing(8)
                .align_y(Alignment::End),
        ]
        .spacing(10);
        for name in &self.added {
            let label = PROVIDERS
                .iter()
                .find(|(id, _)| id == name)
                .map_or(name.as_str(), |(_, label)| label);
            body = body.push(
                row![
                    enzui_widgets::enz_icon("check").size(14.0).into_element(),
                    enz_text(tr!("welcome-provider-added", "name" => label.to_owned()))
                        .into_element(),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        body.into()
    }

    /// What enabling AI downloads: one row per group of features, its total
    /// and where to change the choice later.
    fn downloads(&self) -> Element<'_, Message> {
        let note = |key: &'static str| {
            enz_text(tr(key))
                .tone(TextTone::Muted)
                .wrap(true)
                .into_element()
        };
        let plan = match &self.plan {
            None => return self.section("welcome-downloads-title", note("welcome-models-reading")),
            Some(None) => {
                return self.section(
                    "welcome-downloads-title",
                    column![
                        note("welcome-models-unavailable"),
                        enz_button(tr("shell-retry"), Message::AiEnabled(true))
                            .enabled(!self.plan_loading)
                            .into_element(),
                    ]
                    .spacing(8),
                );
            }
            Some(Some(plan)) if plan.items.is_empty() => {
                return self.section("welcome-downloads-title", note("welcome-downloads-none"));
            }
            Some(Some(plan)) => plan,
        };
        let mut rows = column![].spacing(2);
        for group in download_groups(plan) {
            rows = rows.push(
                enz_preferences_row(tr(group.title))
                    .subtitle(group.models)
                    .subtitle_wrap(true)
                    .icon(group.icon)
                    .control(
                        enz_text(ai_recommended::size(group.bytes))
                            .tone(TextTone::Muted)
                            .into_element(),
                    )
                    .into_element(),
            );
        }
        let mb = plan.bytes().div_ceil(1_000_000);
        let total = tr!("welcome-downloads-total",
            "size" => ai_recommended::size(plan.bytes()),
            "minutes" => mb.saturating_mul(8).div_ceil(25 * 60).max(1).to_string());
        self.section(
            "welcome-downloads-title",
            column![
                rows,
                enz_text(total)
                    .weight_rung(enzui_theme::WeightRung::Semibold)
                    .wrap(true)
                    .into_element(),
                note("welcome-downloads-note"),
            ]
            .spacing(10),
        )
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
fn download_groups(plan: &Plan) -> Vec<DownloadGroup> {
    let mut groups: Vec<DownloadGroup> = Vec::new();
    for item in &plan.items {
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

async fn apply_scale(layout: Vec<display::Change>) -> Result<(), String> {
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
        move || display::apply(&layout),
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
