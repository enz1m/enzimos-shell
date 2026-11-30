//! enzUI password dialogs for the system credential service.
use enzui_core::theme_file::integration::{ThemeEvent, ThemeIntegration, ThemeIntegrationConfig};
use enzui_security::secret::SecretText;
use enzui_shell::{
    arm_delay::ArmGate,
    i18n::{self, tr},
    keyring_prompt::{App as Asker, Command, Event, Kind},
};
use enzui_theme::{EnzTheme, EnzThemeMode};
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    icon::enz_icon,
    text::{TextSize, enz_text},
    text_field::enz_text_field,
};
use iced::{
    Alignment, Element, Length, Subscription, Task,
    widget::{Space, column, container, row},
    window,
};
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
    CapsLock(bool),
    Theme(Box<ThemeEvent>),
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
    checking: bool,
    gate: ArmGate,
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
            checking: false,
            gate: ArmGate::default(),
        }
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
    // The field that takes the first keystroke.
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
    fn height(&self) -> f32 {
        let fields = 1 + usize::from(self.needs_current()) + usize::from(self.needs_confirm());
        230.0 + 70.0 * fields as f32
    }
}

struct App {
    current: Option<Dialog>,
    waiting: VecDeque<Event>,
    caps_lock: bool,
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
                caps_lock: false,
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
        let settings = window::Settings {
            size: iced::Size::new(460.0, dialog.height()),
            resizable: false,
            decorations: false,
            exit_on_close_request: false,
            platform_specific: window::settings::PlatformSpecific {
                application_id: "dev.enzui.KeyringPrompt".into(),
                ..Default::default()
            },
            ..Default::default()
        };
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
                    return iced::widget::operation::focus(d.first_field());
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
            // A click elsewhere unfocuses the field; the compositor gives the
            // dialog its focus back, and the typing should go on landing here.
            Message::Focused(window) => {
                if let Some(d) = self.current.as_mut().filter(|d| d.window == window) {
                    let focus = iced::widget::operation::focus(d.first_field());
                    if d.gate.focused(std::time::Instant::now()) {
                        return Task::batch([focus, ArmGate::wake(Message::Armed)]);
                    }
                    return focus;
                }
            }
            Message::CapsLock(on) => self.caps_lock = on,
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
        let mut input = enz_text_field(label, "", value.expose_secret(), move |text| {
            Message::Input(field, SecretText::new(text))
        })
        .secure(!d.revealed)
        .id(id.into())
        .enabled(!d.checking);
        if submit {
            input = input.on_submit(Message::Submit);
        }
        if let Some(error) = error {
            input = input.error(error);
        } else if self.caps_lock && id == d.first_field() {
            input = input.description(tr("shell-caps-lock-is-on"));
        }
        input.into_element()
    }
    fn view(&self, id: window::Id) -> Element<'_, Message> {
        i18n::localizer().view(|| {
            let Some(d) = self.current.as_ref().filter(|d| d.window == id) else {
                return Space::new().into();
            };
            let palette = self.tokens().palette.clone();
            let icon: Element<'_, Message> = match d.app.as_ref().and_then(|a| a.icon.as_deref()) {
                Some(path) => enzui_shell::icon_theme::source(path).into_app_element(36.0),
                None => enz_icon("key-round").size(24.0).into_element(),
            };
            let mut body = column![
                row![
                    container(icon).center_x(40).center_y(40),
                    enz_text(d.title())
                        .size(TextSize::Title3)
                        .weight_rung(enzui_theme::WeightRung::Semibold)
                        .width(Length::Fill)
                        .into_element(),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
                enz_text(d.description())
                    .muted_on(palette.surface)
                    .width(Length::Fill)
                    .into_element(),
            ]
            .spacing(14);
            if d.needs_current() {
                body = body.push(self.field(
                    d,
                    Field::Current,
                    tr("shell-keyring-current-password"),
                    &d.current,
                    false,
                ));
            }
            body = body.push(self.field(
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
                body = body.push(self.field(
                    d,
                    Field::Confirm,
                    tr("shell-keyring-confirm-password"),
                    &d.confirm,
                    true,
                ));
            }
            body = body.push(Space::new().height(Length::Fill)).push(
                row![
                    enz_button(
                        if d.revealed {
                            tr("shell-hide")
                        } else {
                            tr("shell-show")
                        },
                        Message::Reveal
                    )
                    .kind(ButtonKind::Plain)
                    .icon(if d.revealed { "eye-off" } else { "eye" })
                    .aria_label(tr("shell-show-password"))
                    .selected(d.revealed)
                    .id("keyring-reveal".into())
                    .into_element(),
                    Space::new().width(Length::Fill),
                    enz_button(tr("shell-cancel"), Message::Cancel)
                        .kind(ButtonKind::Secondary)
                        .id("keyring-cancel".into())
                        .into_element(),
                    enz_button(d.action(), Message::Submit)
                        .enabled(d.ready())
                        .id("keyring-submit".into())
                        .into_element()
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
            container(body)
                .padding(24)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(palette.surface.into()),
                    ..Default::default()
                })
                .into()
        })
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
        (iced::Event::Keyboard(iced::keyboard::Event::CapsLockChanged(on)), _) => {
            Some(Message::CapsLock(*on))
        }
        (
            iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                ..
            }),
            iced::event::Status::Ignored,
        ) => Some(Message::Cancel),
        _ => None,
    }
}

// Moves the dialog over the asking app's window when the compositor can find
// one on the current workspace. Otherwise the dialog stays centred on the
// output, as the window rule places it.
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
            caps_lock: false,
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
            Some(Message::Cancel)
        ));
        assert!(keyboard(&escape, iced::event::Status::Captured).is_none());
    }
}
