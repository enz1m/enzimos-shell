//! NetworkManager secret-agent dialog; see enzimos_shell::network_secrets.

use enzimos_shell::i18n::{self, tr};
use enzimos_shell::network_secrets::{Ask, Command, Event, Kind};
use enzimos_shell::system_dialog::{self, Note};
use enzimos_shell::tr;
use enzui_security::secret::SecretText;
use enzui_theme::EnzTheme;
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    text::{TextSize, TextTone, enz_text},
    text_field::enz_text_field,
};
use iced::widget::Space;
use iced::{Element, Length, Subscription, Task, window};
use std::collections::VecDeque;
use std::sync::OnceLock;
use tokio::sync::mpsc;

static COMMANDS: OnceLock<mpsc::UnboundedSender<Command>> = OnceLock::new();

fn send(command: Command) {
    if let Some(commands) = COMMANDS.get() {
        let _ = commands.send(command);
    }
}

#[derive(Clone, Debug)]
enum Message {
    Agent(Event),
    SettingsChanged,
    Value(usize, SecretText),
    Reveal,
    Submit,
    Cancel,
    Closed(window::Id),
    Focused(window::Id),
    Escape,
}

struct Dialog {
    ask: Ask,
    window: window::Id,
    values: Vec<SecretText>,
    revealed: bool,
    sent: bool,
    // The first field is focused once; later window focus keeps the user's field.
    focused: bool,
    settings: Option<enzui_core::file_tree_watch::DirectoryWatchService>,
}

struct App {
    current: Option<Dialog>,
    waiting: VecDeque<Ask>,
    light: bool,
}

fn field_id(index: usize) -> String {
    format!("network-secret-{index}")
}

impl App {
    fn new() -> (Self, Task<Message>) {
        let light = enzimos_shell::settings::Store::from_environment()
            .and_then(|s| s.load().ok())
            .is_some_and(|s| s.light);
        (
            Self {
                current: None,
                waiting: VecDeque::new(),
                light,
            },
            Task::none(),
        )
    }
    fn tokens(&self) -> EnzTheme {
        if self.light {
            EnzTheme::light()
        } else {
            EnzTheme::dark()
        }
    }
    fn open(&mut self, ask: Ask) -> Task<Message> {
        let settings = enzimos_shell::settings::Store::from_environment().and_then(|store| {
            use enzui_core::file_tree_watch::{DirectoryWatchService, linux::LinuxInotifyBackend};
            let watch = DirectoryWatchService::new(LinuxInotifyBackend::new().ok()?);
            watch.watch(store.path().parent()?).ok()?;
            Some(watch)
        });
        i18n::initialize();
        let count = ask.fields.len();
        let mut dialog = Dialog {
            ask,
            window: window::Id::unique(),
            values: (0..count).map(|_| SecretText::new(String::new())).collect(),
            revealed: false,
            sent: false,
            focused: false,
            settings,
        };
        let height = system_dialog::height(self.measured(&dialog), 320.0);
        let (window, open) = window::open(system_dialog::window_settings(
            "dev.enzim.NetworkSecrets",
            height,
        ));
        dialog.window = window;
        self.current = Some(dialog);
        open.discard()
            .chain(iced::widget::operation::focus(field_id(0)))
    }
    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SettingsChanged => i18n::initialize(),
            Message::Agent(Event::Ask(ask)) => {
                if self.current.is_some() {
                    self.waiting.push_back(ask);
                    return Task::none();
                }
                return self.open(ask);
            }
            Message::Agent(Event::Done { id }) => {
                if self.current.as_ref().is_some_and(|d| d.ask.id == id) {
                    // Typed secrets leave memory with the dialog.
                    let window = self.current.take().map(|d| d.window);
                    let close = window.map_or_else(Task::none, window::close);
                    let next = match self.waiting.pop_front() {
                        Some(ask) => self.open(ask),
                        None => Task::none(),
                    };
                    return close.chain(next);
                }
                self.waiting.retain(|ask| ask.id != id);
            }
            Message::Agent(Event::Unavailable(error)) => {
                eprintln!("enzimos-network-secrets: {error}");
            }
            Message::Value(index, text) => {
                if let Some(value) = self.current.as_mut().and_then(|d| d.values.get_mut(index)) {
                    *value = SecretText::new(
                        text.expose_secret()
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(1024)
                            .collect(),
                    );
                }
            }
            Message::Reveal => {
                if let Some(dialog) = self.current.as_mut() {
                    dialog.revealed = !dialog.revealed;
                }
            }
            Message::Submit => {
                if let Some(dialog) = self.current.as_mut()
                    && !dialog.sent
                    && dialog.values.iter().all(|v| !v.is_empty())
                {
                    dialog.sent = true;
                    let values =
                        dialog
                            .ask
                            .fields
                            .iter()
                            .map(|f| f.key.clone())
                            .zip(dialog.values.iter_mut().map(|value| {
                                std::mem::replace(value, SecretText::new(String::new()))
                            }))
                            .collect();
                    send(Command::Answer {
                        id: dialog.ask.id,
                        values,
                    });
                }
            }
            Message::Cancel | Message::Escape => {
                if let Some(dialog) = &self.current {
                    send(Command::Cancel { id: dialog.ask.id });
                }
            }
            Message::Closed(window) => {
                if self.current.as_ref().is_some_and(|d| d.window == window) {
                    return self.update(Message::Cancel);
                }
            }
            Message::Focused(window) => {
                if let Some(dialog) = self
                    .current
                    .as_mut()
                    .filter(|d| d.window == window && !d.focused)
                {
                    dialog.focused = true;
                    return iced::widget::operation::focus(field_id(0));
                }
            }
        }
        Task::none()
    }
    fn measured<'a>(&'a self, dialog: &'a Dialog) -> Element<'a, Message> {
        i18n::localizer().view(|| self.body(dialog))
    }
    fn view(&self, window: window::Id) -> Element<'_, Message> {
        let Some(dialog) = self.current.as_ref().filter(|d| d.window == window) else {
            return Space::new().into();
        };
        system_dialog::surface(self.measured(dialog), &self.tokens().palette)
    }
    fn body<'a>(&'a self, dialog: &'a Dialog) -> Element<'a, Message> {
        let palette = self.tokens().palette;
        let ask = &dialog.ask;
        let (icon, title) = match ask.kind {
            Kind::Vpn => (
                "shield",
                tr!("shell-sign-in-to-2", "arg0" => ask.connection.clone()),
            ),
            Kind::Wifi => (
                "wifi",
                tr!("shell-password-for", "arg0" => ask.connection.clone()),
            ),
            Kind::Enterprise => (
                "wifi",
                tr!("shell-sign-in-to-2", "arg0" => ask.connection.clone()),
            ),
            Kind::Other => (
                "lock-keyhole",
                tr!("shell-needs-a-secret", "arg0" => ask.connection.clone()),
            ),
        };
        let explanation: Element<'_, Message> = if ask.retry {
            enz_text(tr("shell-that-was-not-accepted-check-it-and-try-again"))
                .tone_on(TextTone::Danger, palette.surface)
                .width(Length::Fill)
                .into_element()
        } else if ask.kind == Kind::Vpn {
            system_dialog::message(
                tr("shell-the-vpn-asks-for-this-each-time-it-connects-it-is-not-saved"),
                &palette,
            )
        } else {
            system_dialog::message(tr("shell-the-network-needs-this-to-connect"), &palette)
        };
        let mut sections = vec![system_dialog::header(icon, title), explanation];
        if let Some(message) = &ask.message {
            sections.push(
                enz_text(message.text())
                    .size(TextSize::Footnote)
                    .width(Length::Fill)
                    .into_element(),
            );
        }
        let last = ask.fields.len().saturating_sub(1);
        for (index, field) in ask.fields.iter().enumerate() {
            let input = enz_text_field("", "", dialog.values[index].expose_secret(), move |text| {
                Message::Value(index, SecretText::new(text))
            })
            .secure(field.secret && !dialog.revealed)
            .id(field_id(index).into())
            .enabled(!dialog.sent);
            let input = if index == last {
                input.on_submit(Message::Submit)
            } else {
                input
            };
            sections.push(system_dialog::field(
                &i18n::current().text(&field.label),
                Note::None,
                input,
                &palette,
            ));
        }
        let reveal = ask.fields.iter().any(|f| f.secret).then(|| {
            enz_button(
                if dialog.revealed {
                    tr("shell-hide")
                } else {
                    tr("shell-show")
                },
                Message::Reveal,
            )
            .kind(ButtonKind::Plain)
            .icon(if dialog.revealed { "eye-off" } else { "eye" })
            .aria_label(tr("shell-show-password"))
            .selected(dialog.revealed)
            .into_element()
        });
        let ready = !dialog.sent && dialog.values.iter().all(|v| !v.is_empty());
        system_dialog::body(
            sections,
            system_dialog::actions(
                reveal,
                [
                    enz_button(enzimos_shell::i18n::tr("shell-cancel"), Message::Cancel)
                        .kind(ButtonKind::Secondary)
                        .into_element(),
                    enz_button(
                        if dialog.sent {
                            enzimos_shell::i18n::tr("shell-connecting")
                        } else {
                            enzimos_shell::i18n::tr("shell-connect")
                        },
                        Message::Submit,
                    )
                    .kind(ButtonKind::Accent)
                    .enabled(ready)
                    .into_element(),
                ],
            ),
        )
    }
    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            self.current
                .as_ref()
                .and_then(|dialog| dialog.settings.as_ref())
                .map_or_else(Subscription::none, |watch| {
                    watch.subscription().map(|_| Message::SettingsChanged)
                }),
            Subscription::run(agent).map(Message::Agent),
            window::close_requests().map(Message::Closed),
            window::events().filter_map(|(id, event)| {
                matches!(event, window::Event::Focused).then_some(Message::Focused(id))
            }),
            iced::event::listen_with_interest(iced::event::Interest::KEYBOARD, |event, _, _| {
                match event {
                    iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                        key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                        ..
                    }) => Some(Message::Escape),
                    _ => None,
                }
            }),
        ])
    }
}

fn agent() -> impl iced::futures::Stream<Item = Event> {
    iced::stream::channel(16, async move |mut output| {
        use iced::futures::SinkExt;
        let (events, mut incoming) = mpsc::unbounded_channel();
        let (commands, receiver) = mpsc::unbounded_channel();
        let _ = COMMANDS.set(commands);
        let forward = async {
            while let Some(event) = incoming.recv().await {
                if output.send(event).await.is_err() {
                    break;
                }
            }
        };
        let serve = enzimos_shell::dialog_process::connect(events, receiver);
        tokio::select! {
            result = serve => {
                if let Err(error) = result {
                    if error.kind() == std::io::ErrorKind::UnexpectedEof {
                        std::process::exit(0);
                    }
                    eprintln!("enzimos-network-secrets: {error}");
                    std::process::exit(1);
                }
            }
            () = forward => std::process::exit(0),
        }
    })
}

fn main() -> iced::Result {
    if let Err(error) = enzimos_shell::dialog_process::prepare::<Event>() {
        eprintln!("Credential dialog unavailable: {error}");
        std::process::exit(1);
    }
    i18n::initialize();
    enzimos_shell::polkit_agent::exit_with_parent();
    enzui_widgets::app_setup::run_with_services(
        iced::daemon(App::new, App::update, App::view)
            .title(|_: &App, _| tr("shell-network-sign-in").to_owned())
            .theme(|app: &App, _| app.tokens().iced_theme())
            .subscription(App::subscription),
        enzui_widgets::app_setup::AppServices::default()
            .localizer(enzimos_shell::i18n::localizer().clone()),
    )
}

#[test]
fn queued_sign_in_follows_language_changes() {
    const CHILD: &str = "ENZIM_SIGN_IN_LANGUAGE_TEST";
    let Some(path) = std::env::var_os(CHILD) else {
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(
            std::process::Command::new(std::env::current_exe().unwrap())
                .env(CHILD, file.path())
                .env("ENZUI_SHELL_SETTINGS", file.path())
                .arg("queued_sign_in_follows_language_changes")
                .status()
                .unwrap()
                .success()
        );
        return;
    };
    let (mut app, _) = App::new();
    let (kind, message, fields) = enzimos_shell::network_secrets::fields(
        &Default::default(),
        "802-11-wireless-security",
        &[],
    )
    .unwrap();
    let ask = |id| {
        Message::Agent(Event::Ask(Ask {
            id,
            connection: "Example".into(),
            kind,
            message: message.clone(),
            retry: false,
            fields: fields.clone(),
        }))
    };
    std::fs::write(&path, r#"{"language":"de"}"#).unwrap();
    let _ = app.update(ask(1));
    let _ = app.update(ask(2));
    assert_eq!(tr("shell-connect"), "Verbinden");
    std::fs::write(&path, r#"{"language":"fr"}"#).unwrap();
    let _ = app.update(Message::Agent(Event::Done { id: 1 }));
    let label = app.current.as_ref().unwrap().ask.fields[0].label.clone();
    assert_eq!(i18n::current().text(&label), "Mot de passe Wi-Fi");
    assert_eq!(tr("shell-connect"), "Connecter");
    std::fs::write(&path, r#"{"language":"de"}"#).unwrap();
    let _ = app.update(Message::SettingsChanged);
    assert_eq!(i18n::current().text(&label), "Wi‑Fi-Passwort");
}
