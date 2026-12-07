//! enzUI password dialogs for the system credential service.
use enzui_core::theme_file::integration::{ThemeEvent, ThemeIntegration, ThemeIntegrationConfig};
use enzui_security::secret::SecretText;
use enzui_shell::{
    arm_delay::ArmGate,
    i18n::{self, tr},
    keyring_prompt::{App as Asker, Command, Event, Kind},
    system_dialog::{self, Note},
};
use enzui_theme::{EnzTheme, EnzThemeMode};
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    icon::enz_icon,
    text::{TextTone, enz_text},
    text_field::enz_text_field,
};
use iced::{Element, Subscription, Task, widget::Space, window};
use std::{collections::VecDeque, sync::OnceLock};
use tokio::sync::mpsc;

static COMMANDS: OnceLock<mpsc::Sender<Command>> = OnceLock::new();
fn send(command: Command) {
    if let Some(sender) = COMMANDS.get() {
        let _ = sender.try_send(command);
    }
}

const CURRENT: &str = "keyring-current";
const PASSWORD: &str = "keyring-password";
const CONFIRM: &str = "keyring-confirm";
const MAX_SECRET: usize = 4096;
const APP_ID: &str = "dev.enzui.KeyringPrompt";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Current,
    Password,
    Confirm,
}

#[derive(Debug, Clone)]
enum Message {
    Service(Event),
    Input(Field, SecretText),
    Reveal,
    Submit,
    Cancel,
    Closed(window::Id),
    Focused(window::Id),
    Shown(window::Id),
    Armed,
    Theme(Box<ThemeEvent>),
    /// Asks whether to replace a Login keyring whose password is unknown.
    StartOver,
    KeepKeyring,
    ConfirmStartOver,
    StartedOver(Result<(), String>),
    Escape,
}

/// Where starting the Login keyring over stands.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Recovery {
    Offered,
    Confirming,
    Working,
    Failed,
}

struct Dialog {
    id: u64,
    kind: Kind,
    label: String,
    login: bool,
    app: Option<Asker>,
    window: window::Id,
    current: SecretText,
    password: SecretText,
    confirm: SecretText,
    revealed: bool,
    retry: bool,
    /// A password was refused at least once.
    refused: bool,
    recovery: Option<Recovery>,
    checking: bool,
    gate: ArmGate,
    height: f32,
}

impl Dialog {
    fn new(id: u64, kind: Kind, label: String, login: bool, app: Option<Asker>) -> Self {
        Self {
            id,
            kind,
            label,
            login,
            app,
            window: window::Id::unique(),
            current: SecretText::new(String::new()),
            password: SecretText::new(String::new()),
            confirm: SecretText::new(String::new()),
            revealed: false,
            retry: false,
            refused: false,
            recovery: None,
            checking: false,
            gate: ArmGate::default(),
            height: 320.0,
        }
    }
    /// After a refused password, the Login keyring may still use a password from before an
    /// administrator reset; offer the previous password or a fresh keyring.
    fn offers_start_over(&self) -> bool {
        self.login && self.kind == Kind::Unlock && self.refused
    }
    fn needs_current(&self) -> bool {
        matches!(
            self.kind,
            Kind::Change {
                current_required: true
            }
        )
    }
    fn needs_confirm(&self) -> bool {
        !matches!(self.kind, Kind::Unlock)
    }
    fn first_field(&self) -> &'static str {
        if self.needs_current() {
            CURRENT
        } else {
            PASSWORD
        }
    }
    fn mismatch(&self) -> bool {
        self.needs_confirm()
            && !self.confirm.is_empty()
            && self.password.expose_secret() != self.confirm.expose_secret()
    }
    fn ready(&self) -> bool {
        let fits = |s: &SecretText| s.expose_secret().len() <= MAX_SECRET;
        !self.checking
            && !self.password.is_empty()
            && fits(&self.password)
            && (!self.needs_current() || (!self.current.is_empty() && fits(&self.current)))
            && (!self.needs_confirm()
                || self.password.expose_secret() == self.confirm.expose_secret())
    }
    fn clear(&mut self) {
        self.current = SecretText::new(String::new());
        self.password = SecretText::new(String::new());
        self.confirm = SecretText::new(String::new());
    }
    fn title(&self) -> String {
        let app = self.app.as_ref().map(|app| app.name.clone());
        match (self.kind, app) {
            (Kind::Unlock, Some(app)) => {
                enzui_shell::tr!("shell-keyring-unlock-app", "app" => app)
            }
            (Kind::Unlock, None) => tr("shell-keyring-unlock-any").to_owned(),
            (Kind::Create, Some(app)) => {
                enzui_shell::tr!("shell-keyring-create-app", "app" => app)
            }
            (Kind::Create, None) => tr("shell-keyring-create-any").to_owned(),
            (Kind::Change { .. }, _) => tr("shell-keyring-change").to_owned(),
        }
    }
    fn description(&self) -> String {
        let keyring = self.label.clone();
        match self.kind {
            Kind::Unlock if self.offers_start_over() => {
                tr("shell-keyring-unlock-login-previous-password").to_owned()
            }
            Kind::Unlock if self.login => tr("shell-keyring-unlock-login-description").to_owned(),
            Kind::Unlock => {
                enzui_shell::tr!("shell-keyring-unlock-description", "keyring" => keyring)
            }
            Kind::Create => {
                enzui_shell::tr!("shell-keyring-create-description", "keyring" => keyring)
            }
            Kind::Change { .. } => {
                enzui_shell::tr!("shell-keyring-change-description", "keyring" => keyring)
            }
        }
    }
    fn action(&self) -> &'static str {
        if self.checking {
            tr("shell-checking")
        } else {
            match self.kind {
                Kind::Unlock => tr("shell-keyring-unlock-action"),
                Kind::Create => tr("shell-keyring-create-action"),
                Kind::Change { .. } => tr("shell-keyring-change-action"),
            }
        }
    }
}

struct App {
    current: Option<Dialog>,
    waiting: VecDeque<Event>,
    themes: ThemeIntegration,
}

fn light() -> bool {
    enzui_shell::settings::Store::from_environment()
        .and_then(|s| s.load().ok())
        .is_some_and(|s| s.light)
}

fn mode(light: bool) -> EnzThemeMode {
    if light {
        EnzThemeMode::Light
    } else {
        EnzThemeMode::Dark
    }
}

impl App {
    fn new() -> (Self, Task<Message>) {
        let (mut themes, boot) = ThemeIntegration::boot_with(
            ThemeIntegrationConfig::from_env()
                .shared_theme_only()
                .follow_system_theme(false),
        );
        themes.set_mode_override(Some(mode(light())));
        (
            Self {
                current: None,
                waiting: VecDeque::new(),
                themes,
            },
            boot.map(|event| Message::Theme(Box::new(event))),
        )
    }
    fn tokens(&self) -> &EnzTheme {
        self.themes.theme()
    }
    fn open(&mut self, event: Event) -> Task<Message> {
        let Event::Begin {
            id,
            kind,
            label,
            login,
            app,
            activation,
        } = event
        else {
            return Task::none();
        };
        i18n::initialize();
        self.themes.set_mode_override(Some(mode(light())));
        let mut dialog = Dialog::new(id, kind, label, login, app);
        let height = system_dialog::height(self.measured(&dialog), 320.0);
        dialog.height = height;
        let settings = system_dialog::window_settings(APP_ID, height);
        let (window, open) = match activation {
            Some(token) => window::open_with_activation(
                settings,
                window::ActivationToken::for_platform(
                    window::ActivationPlatform::Wayland,
                    token.expose_secret().to_owned(),
                ),
            ),
            None => window::open(settings),
        };
        dialog.window = window;
        let first = dialog.first_field();
        let asker = dialog.app.as_ref().map(|app| app.id.clone());
        self.current = Some(dialog);
        open.map(Message::Shown)
            .chain(iced::widget::operation::focus(first))
            .chain(Task::future(center_over(asker)).discard())
    }
    /// Fits the window to changed content: the compositor keeps a mapped prompt's size, so
    /// taller content reopens it and shorter content shrinks it in place.
    fn refit(&mut self) -> Task<Message> {
        let Some(d) = self.current.as_ref() else {
            return Task::none();
        };
        let needed = system_dialog::height(self.measured(d), d.height);
        let Some(d) = self.current.as_mut() else {
            return Task::none();
        };
        match system_dialog::refit(needed, d.height) {
            system_dialog::Refit::Keep => Task::none(),
            system_dialog::Refit::Shrink(height) => {
                d.height = height;
                system_dialog::shrink(APP_ID, height)
            }
            system_dialog::Refit::Reopen(height) => {
                d.height = height;
                d.gate = ArmGate::default();
                let close = window::close(d.window);
                let (window, open) = window::open(system_dialog::window_settings(APP_ID, height));
                d.window = window;
                let first = d.first_field();
                close
                    .chain(open.map(Message::Shown))
                    .chain(iced::widget::operation::focus(first))
            }
        }
    }
    fn update(&mut self, message: Message) -> Task<Message> {
        // Typing aimed at another window must not reach a dialog that just took focus.
        if matches!(message, Message::Input(..) | Message::Submit)
            && !self.current.as_ref().is_some_and(|d| d.gate.armed())
        {
            return Task::none();
        }
        match message {
            Message::Theme(event) => {
                return self
                    .themes
                    .update(*event)
                    .map(|event| Message::Theme(Box::new(event)));
            }
            Message::Service(event @ Event::Begin { .. }) => {
                if self.current.is_some() {
                    self.waiting.push_back(event);
                } else {
                    return self.open(event);
                }
            }
            Message::Service(Event::Retry { id }) => {
                if let Some(d) = self.current.as_mut().filter(|d| d.id == id) {
                    d.clear();
                    d.checking = false;
                    d.retry = true;
                    d.refused = true;
                    if d.offers_start_over() && d.recovery.is_none() {
                        d.recovery = Some(Recovery::Offered);
                    }
                    let focus = iced::widget::operation::focus(d.first_field());
                    return focus.chain(self.refit());
                }
            }
            Message::Service(Event::Done { id }) => {
                self.waiting
                    .retain(|e| !matches!(e, Event::Begin { id: queued, .. } if *queued == id));
                if self.current.as_ref().is_some_and(|d| d.id == id) {
                    let Some(d) = self.current.take() else {
                        return Task::none();
                    };
                    let close = window::close(d.window);
                    drop(d);
                    let next = self
                        .waiting
                        .pop_front()
                        .map_or_else(Task::none, |e| self.open(e));
                    return close.chain(next);
                }
            }
            Message::Input(field, text) => {
                if let Some(d) = self.current.as_mut().filter(|d| !d.checking) {
                    let text = SecretText::new(
                        text.expose_secret()
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(MAX_SECRET)
                            .collect(),
                    );
                    match field {
                        Field::Current => d.current = text,
                        Field::Password => d.password = text,
                        Field::Confirm => d.confirm = text,
                    }
                }
            }
            Message::Reveal => {
                if let Some(d) = self.current.as_mut() {
                    d.revealed = !d.revealed;
                }
            }
            Message::Submit => {
                if let Some(d) = self.current.as_mut().filter(|d| d.ready()) {
                    d.checking = true;
                    d.retry = false;
                    let password =
                        std::mem::replace(&mut d.password, SecretText::new(String::new()));
                    let current = std::mem::replace(&mut d.current, SecretText::new(String::new()));
                    d.confirm = SecretText::new(String::new());
                    send(match d.kind {
                        Kind::Change { .. } => Command::Change {
                            id: d.id,
                            current,
                            new: password,
                        },
                        Kind::Unlock | Kind::Create => Command::Answer { id: d.id, password },
                    });
                }
            }
            Message::Escape => {
                // Escape on the start-over question only steps back from it.
                let confirming = self.current.as_ref().is_some_and(|d| {
                    matches!(d.recovery, Some(Recovery::Confirming | Recovery::Failed))
                });
                return self.update(if confirming {
                    Message::KeepKeyring
                } else {
                    Message::Cancel
                });
            }
            Message::Cancel => {
                if let Some(d) = &self.current {
                    send(Command::Cancel { id: d.id });
                }
            }
            Message::Closed(id) => {
                if self.current.as_ref().is_some_and(|d| d.window == id) {
                    return self.update(Message::Cancel);
                }
            }
            Message::Shown(window) => {
                if let Some(d) = self.current.as_mut().filter(|d| d.window == window) {
                    d.gate.shown(std::time::Instant::now());
                    return ArmGate::wake(Message::Armed);
                }
            }
            Message::Armed => {}
            Message::StartOver => {
                if let Some(d) = self
                    .current
                    .as_mut()
                    .filter(|d| !d.checking && d.recovery == Some(Recovery::Offered))
                {
                    d.recovery = Some(Recovery::Confirming);
                    return self.refit();
                }
            }
            Message::KeepKeyring => {
                if let Some(d) = self
                    .current
                    .as_mut()
                    .filter(|d| d.recovery != Some(Recovery::Working))
                {
                    d.recovery = Some(Recovery::Offered);
                    let focus = iced::widget::operation::focus(d.first_field());
                    return self.refit().chain(focus);
                }
            }
            Message::ConfirmStartOver => {
                if let Some(d) = self.current.as_mut().filter(|d| {
                    d.gate.armed()
                        && matches!(d.recovery, Some(Recovery::Confirming | Recovery::Failed))
                }) {
                    d.recovery = Some(Recovery::Working);
                    return Task::perform(
                        async {
                            enzui_shell::keyring_reset::start_over()
                                .await
                                .map(|_| ())
                                .inspect_err(|error| eprintln!("enzui-keyring-prompt: {error}"))
                        },
                        Message::StartedOver,
                    );
                }
            }
            Message::StartedOver(result) => {
                let Some(d) = self.current.as_mut() else {
                    return Task::none();
                };
                if result.is_err() {
                    d.recovery = Some(Recovery::Failed);
                    return self.refit();
                }
                // The restarted service no longer holds this request; close it here.
                let id = d.id;
                send(Command::Cancel { id });
                return self.update(Message::Service(Event::Done { id }));
            }
            // Restore field focus when the compositor returns focus to the dialog.
            Message::Focused(window) => {
                if let Some(d) = self.current.as_mut().filter(|d| d.window == window) {
                    let focus = iced::widget::operation::focus(d.first_field());
                    if d.gate.focused(std::time::Instant::now()) {
                        return Task::batch([focus, ArmGate::wake(Message::Armed)]);
                    }
                    return focus;
                }
            }
        }
        Task::none()
    }
    fn field<'a>(
        &self,
        d: &'a Dialog,
        field: Field,
        label: &'a str,
        value: &'a SecretText,
        submit: bool,
    ) -> Element<'a, Message> {
        let (id, error) = match field {
            Field::Current => (
                CURRENT,
                d.retry
                    .then(|| tr("shell-keyring-incorrect-current-password")),
            ),
            Field::Password => (
                PASSWORD,
                (d.retry && matches!(d.kind, Kind::Unlock))
                    .then(|| tr("shell-keyring-incorrect-password")),
            ),
            Field::Confirm => (
                CONFIRM,
                d.mismatch().then(|| tr("shell-keyring-passwords-differ")),
            ),
        };
        let mut input = enz_text_field("", "", value.expose_secret(), move |text| {
            Message::Input(field, SecretText::new(text))
        })
        .secure(!d.revealed)
        .id(id.into())
        .enabled(!d.checking);
        if submit {
            input = input.on_submit(Message::Submit);
        }
        let note = error.map_or(Note::None, Note::Error);
        system_dialog::field(label, note, input, &self.tokens().palette)
    }
    fn measured<'a>(&'a self, d: &'a Dialog) -> Element<'a, Message> {
        i18n::localizer().view(|| self.body(d))
    }
    fn view(&self, id: window::Id) -> Element<'_, Message> {
        let Some(d) = self.current.as_ref().filter(|d| d.window == id) else {
            return Space::new().into();
        };
        system_dialog::surface(self.measured(d), &self.tokens().palette)
    }
    fn start_over_body<'a>(
        &'a self,
        d: &'a Dialog,
        symbol: Element<'a, Message>,
    ) -> Element<'a, Message> {
        let palette = &self.tokens().palette;
        let working = d.recovery == Some(Recovery::Working);
        let mut sections = vec![
            system_dialog::header_with(symbol, tr("shell-keyring-start-over-title"), None),
            system_dialog::message(
                enzui_shell::tr!(
                    "shell-keyring-start-over-description",
                    "folder" => enzui_shell::keyring_reset::backup_folder()
                ),
                palette,
            ),
        ];
        if d.recovery == Some(Recovery::Failed) {
            sections.push(
                enz_text(tr("shell-keyring-start-over-failed"))
                    .tone_on(TextTone::Danger, palette.surface)
                    .width(iced::Length::Fill)
                    .into_element(),
            );
        }
        system_dialog::body(
            sections,
            system_dialog::actions(
                None,
                [
                    enz_button(tr("shell-keyring-keep-keyring"), Message::KeepKeyring)
                        .kind(ButtonKind::Secondary)
                        .enabled(!working)
                        .id("keyring-keep".into())
                        .into_element(),
                    enz_button(
                        if working {
                            tr("shell-keyring-starting-over")
                        } else {
                            tr("shell-keyring-start-over-action")
                        },
                        Message::ConfirmStartOver,
                    )
                    .kind(ButtonKind::Destructive)
                    .enabled(!working)
                    .id("keyring-start-over-confirm".into())
                    .into_element(),
                ],
            ),
        )
    }
    fn body<'a>(&'a self, d: &'a Dialog) -> Element<'a, Message> {
        let palette = &self.tokens().palette;
        // The asking application's own icon, when it has one.
        let symbol: Element<'_, Message> = match d.app.as_ref().and_then(|a| a.icon.as_deref()) {
            Some(path) => enzui_shell::icon_theme::source(path).into_app_element(24.0),
            None => enz_icon("key-round").size(20.0).into_element(),
        };
        if matches!(
            d.recovery,
            Some(Recovery::Confirming | Recovery::Working | Recovery::Failed)
        ) {
            return self.start_over_body(d, symbol);
        }
        let mut sections = vec![
            system_dialog::header_with(symbol, d.title(), None),
            system_dialog::message(d.description(), palette),
        ];
        if d.needs_current() {
            sections.push(self.field(
                d,
                Field::Current,
                tr("shell-keyring-current-password"),
                &d.current,
                false,
            ));
        }
        sections.push(self.field(
            d,
            Field::Password,
            if matches!(d.kind, Kind::Unlock) {
                tr("shell-password")
            } else {
                tr("shell-keyring-new-password")
            },
            &d.password,
            !d.needs_confirm(),
        ));
        if d.needs_confirm() {
            sections.push(self.field(
                d,
                Field::Confirm,
                tr("shell-keyring-confirm-password"),
                &d.confirm,
                true,
            ));
        }
        let reveal = enz_button(
            if d.revealed {
                tr("shell-hide")
            } else {
                tr("shell-show")
            },
            Message::Reveal,
        )
        .kind(ButtonKind::Plain)
        .icon(if d.revealed { "eye-off" } else { "eye" })
        .aria_label(tr("shell-show-password"))
        .selected(d.revealed)
        .id("keyring-reveal".into())
        .into_element();
        if d.recovery.is_some() {
            sections.push(
                enz_button(tr("shell-keyring-start-over"), Message::StartOver)
                    .kind(ButtonKind::Plain)
                    .icon("rotate-ccw")
                    .enabled(!d.checking)
                    .id("keyring-start-over".into())
                    .into_element(),
            );
        }
        system_dialog::body(
            sections,
            system_dialog::actions(
                Some(reveal),
                [
                    enz_button(tr("shell-cancel"), Message::Cancel)
                        .kind(ButtonKind::Secondary)
                        .id("keyring-cancel".into())
                        .into_element(),
                    enz_button(d.action(), Message::Submit)
                        .kind(ButtonKind::Accent)
                        .enabled(d.ready())
                        .id("keyring-submit".into())
                        .into_element(),
                ],
            ),
        )
    }
    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            Subscription::run(service).map(Message::Service),
            self.themes
                .subscription()
                .map(|event| Message::Theme(Box::new(event))),
            window::close_requests().map(Message::Closed),
            window::events().filter_map(|(id, event)| {
                matches!(event, window::Event::Focused).then_some(Message::Focused(id))
            }),
            iced::event::listen_with_interest(
                iced::event::Interest::KEYBOARD,
                |event, status, _| keyboard(&event, status),
            ),
        ])
    }
}

// Only the focused password field takes text or submits; a key nothing handled can
// only cancel.
fn keyboard(event: &iced::Event, status: iced::event::Status) -> Option<Message> {
    match (event, status) {
        (
            iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                ..
            }),
            iced::event::Status::Ignored,
        ) => Some(Message::Escape),
        _ => None,
    }
}

async fn center_over(app_id: Option<String>) {
    let Some(app_id) = app_id else {
        return;
    };
    let Ok(compositor) = enzui_shell::compositor::Compositor::from_environment() else {
        return;
    };
    for _ in 0..20 {
        if compositor
            .center_dialog_over("dev.enzui.KeyringPrompt", &app_id)
            .await
            .unwrap_or(true)
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

fn service() -> impl iced::futures::Stream<Item = Event> {
    iced::stream::channel(16, async move |mut output| {
        use iced::futures::SinkExt;
        let (events, mut receiver) = mpsc::channel(16);
        let (commands, input) = mpsc::channel(16);
        let _ = COMMANDS.set(commands);
        let forward = async {
            while let Some(event) = receiver.recv().await {
                if output.send(event).await.is_err() {
                    break;
                }
            }
        };
        tokio::select! {
            result = enzui_shell::keyring_prompt::run(events, input) => {
                if let Err(error) = result {
                    eprintln!("enzui-keyring-prompt: {error}");
                    std::process::exit(1);
                }
            }
            () = forward => {}
        }
    })
}

fn main() -> iced::Result {
    i18n::initialize();
    enzui_widgets::app_setup::run_with_services(
        iced::daemon(App::new, App::update, App::view)
            .title(|_: &App, _| tr("shell-keyring-title").to_owned())
            .theme(|app: &App, _| app.tokens().iced_theme())
            .subscription(App::subscription),
        enzui_widgets::app_setup::AppServices::default().localizer(i18n::localizer().clone()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use enzui_shell::arm_delay::ARM_DELAY;
    use std::time::Instant;

    fn app() -> App {
        App {
            current: None,
            waiting: VecDeque::new(),
            themes: ThemeIntegration::boot_with(
                ThemeIntegrationConfig::from_env().shared_theme_only(),
            )
            .0,
        }
    }

    fn begin(app: &mut App, kind: Kind) {
        let _ = app.open(Event::Begin {
            id: 3,
            kind,
            label: "Login".into(),
            login: true,
            app: Some(Asker {
                id: "io.github.enzui.Music".into(),
                name: "Music".into(),
                icon: None,
            }),
            activation: None,
        });
        app.current
            .as_mut()
            .unwrap()
            .gate
            .shown(Instant::now().checked_sub(ARM_DELAY).unwrap());
    }

    // A refit can reopen the window, which disarms it until it is shown again.
    fn arm(app: &mut App) {
        app.current
            .as_mut()
            .unwrap()
            .gate
            .shown(Instant::now().checked_sub(ARM_DELAY).unwrap());
    }

    fn type_into(app: &mut App, field: Field, text: &str) {
        let _ = app.update(Message::Input(field, SecretText::new(text.into())));
    }

    #[test]
    fn unlock_names_the_app_and_sends_the_password_once() {
        let mut app = app();
        begin(&mut app, Kind::Unlock);
        let dialog = app.current.as_ref().unwrap();
        assert!(dialog.title().contains("Music"));
        assert!(!dialog.ready());
        type_into(&mut app, Field::Password, "secret");
        assert!(app.current.as_ref().unwrap().ready());
        let _ = app.update(Message::Submit);
        let dialog = app.current.as_ref().unwrap();
        assert!(dialog.checking && dialog.password.is_empty());
        let _ = app.update(Message::Service(Event::Retry { id: 3 }));
        let dialog = app.current.as_ref().unwrap();
        assert!(dialog.retry && !dialog.checking && dialog.password.is_empty());
    }

    #[test]
    fn a_refused_login_password_offers_a_fresh_keyring() {
        let mut app = app();
        begin(&mut app, Kind::Unlock);
        let dialog = app.current.as_ref().unwrap();
        assert!(!dialog.offers_start_over() && dialog.recovery.is_none());
        let first = dialog.description();
        type_into(&mut app, Field::Password, "new-account-password");
        let _ = app.update(Message::Submit);
        let _ = app.update(Message::Service(Event::Retry { id: 3 }));
        let dialog = app.current.as_ref().unwrap();
        assert_eq!(dialog.recovery, Some(Recovery::Offered));
        assert_ne!(dialog.description(), first);
        let _ = app.update(Message::StartOver);
        assert_eq!(
            app.current.as_ref().unwrap().recovery,
            Some(Recovery::Confirming)
        );
        // Escape steps back from the question instead of cancelling the unlock.
        let _ = app.update(Message::Escape);
        assert_eq!(
            app.current.as_ref().unwrap().recovery,
            Some(Recovery::Offered)
        );
        let _ = app.update(Message::StartOver);
        arm(&mut app);
        let _ = app.update(Message::ConfirmStartOver);
        assert_eq!(
            app.current.as_ref().unwrap().recovery,
            Some(Recovery::Working)
        );
        let _ = app.update(Message::StartedOver(Err("stopped".into())));
        assert_eq!(
            app.current.as_ref().unwrap().recovery,
            Some(Recovery::Failed)
        );
        let _ = app.update(Message::StartedOver(Ok(())));
        assert!(app.current.is_none());
    }

    #[test]
    fn other_keyrings_never_offer_to_start_over() {
        let mut app = app();
        begin(&mut app, Kind::Unlock);
        app.current.as_mut().unwrap().login = false;
        let _ = app.update(Message::Service(Event::Retry { id: 3 }));
        assert!(app.current.as_ref().unwrap().recovery.is_none());
        let _ = app.update(Message::StartOver);
        let _ = app.update(Message::ConfirmStartOver);
        assert_ne!(
            app.current.as_ref().unwrap().recovery,
            Some(Recovery::Working)
        );
    }

    #[test]
    fn typing_before_the_dialog_is_armed_is_ignored() {
        let mut app = app();
        begin(&mut app, Kind::Unlock);
        app.current.as_mut().unwrap().gate = ArmGate::default();
        app.current.as_mut().unwrap().gate.shown(Instant::now());
        type_into(&mut app, Field::Password, "typed-elsewhere");
        assert!(app.current.as_ref().unwrap().password.is_empty());
    }

    #[test]
    fn a_new_password_must_be_confirmed() {
        let mut app = app();
        begin(&mut app, Kind::Create);
        type_into(&mut app, Field::Password, "first");
        type_into(&mut app, Field::Confirm, "other");
        let dialog = app.current.as_ref().unwrap();
        assert!(dialog.mismatch() && !dialog.ready());
        type_into(&mut app, Field::Confirm, "first");
        assert!(app.current.as_ref().unwrap().ready());
    }

    #[test]
    fn a_locked_keyring_change_asks_for_the_current_password_first() {
        let mut app = app();
        begin(
            &mut app,
            Kind::Change {
                current_required: true,
            },
        );
        let dialog = app.current.as_ref().unwrap();
        assert_eq!(dialog.first_field(), CURRENT);
        type_into(&mut app, Field::Password, "new");
        type_into(&mut app, Field::Confirm, "new");
        assert!(!app.current.as_ref().unwrap().ready());
        type_into(&mut app, Field::Current, "old");
        assert!(app.current.as_ref().unwrap().ready());
    }

    #[test]
    fn escape_cancels_only_when_no_widget_used_it() {
        let escape = iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
            modified_key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
            key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
            physical_key: iced::keyboard::key::Physical::Unidentified(
                iced::keyboard::key::NativeCode::Unidentified,
            ),
            location: iced::keyboard::Location::Standard,
            modifiers: iced::keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        });
        assert!(matches!(
            keyboard(&escape, iced::event::Status::Ignored),
            Some(Message::Escape)
        ));
        assert!(keyboard(&escape, iced::event::Status::Captured).is_none());
    }
}
