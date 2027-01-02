//! The enzUI polkit authentication agent: registers for this login session
//! and shows a password dialog whenever an action needs an administrator.

use enzimos_shell::arm_delay::ArmGate;
use enzimos_shell::i18n::{self, tr};
use enzimos_shell::polkit_agent::{AuthRequest, Command, Event, scan_allowed};
use enzimos_shell::system_dialog::{self, Note, Refit};
use enzui_security::secret::SecretText;
use enzui_theme::EnzTheme;
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    text::{TextSize, enz_text},
    text_field::enz_text_field,
};
use iced::widget::{Space, column, row};
use iced::{Alignment, Element, Length, Subscription, Task, window};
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
    Password(SecretText),
    Submit,
    Cancel,
    NextIdentity,
    Closed(window::Id),
    Focused(window::Id),
    Shown(window::Id),
    Armed,
    Appearance,
}

const APP_ID: &str = "dev.enzim.Authentication";

struct Dialog {
    request: AuthRequest,
    window: window::Id,
    height: f32,
    uid: u32,
    prompt: Option<(String, bool)>,
    password: SecretText,
    notice: Option<(String, bool)>,
    checking: bool,
    fingerprint: Reader,
    requested: bool,
    gate: ArmGate,
}

/// What the prompt says about the fingerprint reader.
#[derive(Clone, Debug, PartialEq)]
enum Reader {
    Absent,
    /// Allowed here, but not listening for a touch yet.
    Preparing,
    Listening(String),
    Unavailable,
}

impl Reader {
    fn offered(&self) -> bool {
        matches!(self, Self::Preparing | Self::Listening(_))
    }

    fn text(&self) -> Option<&str> {
        match self {
            Self::Absent => None,
            Self::Preparing => Some(tr("shell-fingerprint-approval-preparing")),
            Self::Listening(hint) => Some(hint),
            Self::Unavailable => Some(tr("shell-fingerprint-approval-unavailable")),
        }
    }
}

struct App {
    current: Option<Dialog>,
    waiting: VecDeque<AuthRequest>,
    theme: EnzTheme,
}

impl Dialog {
    fn scan_allowed(&self) -> bool {
        self.request.supports_scan
            && self.uid == rustix::process::getuid().as_raw()
            && scan_allowed(&self.request.action)
    }

    fn expected_reader(&self) -> Reader {
        if self.request.fingerprint && self.scan_allowed() {
            Reader::Preparing
        } else {
            Reader::Absent
        }
    }

    fn offer_scan(&mut self) {
        if self.scan_allowed()
            && self.gate.armed()
            && !self.requested
            && !self.checking
            && matches!(self.prompt, Some((_, true)))
        {
            self.requested = true;
            send(Command::Scan {
                id: self.request.id,
            });
        }
    }
}

impl App {
    fn new() -> (Self, Task<Message>) {
        (
            Self {
                current: None,
                waiting: VecDeque::new(),
                theme: EnzTheme::dark(),
            },
            Task::none(),
        )
    }
    fn open(&mut self, request: AuthRequest) -> Task<Message> {
        i18n::initialize();
        let (theme, themed) = system_dialog::theme();
        self.theme = theme;
        let mut dialog = Dialog {
            uid: request.preferred,
            request,
            window: window::Id::unique(),
            height: 0.0,
            prompt: None,
            password: SecretText::new(String::new()),
            notice: None,
            checking: false,
            fingerprint: Reader::Absent,
            requested: false,
            gate: ArmGate::default(),
        };
        dialog.fingerprint = dialog.expected_reader();
        dialog.height = self.needed(&dialog, 300.0);
        let (window, open) = window::open(system_dialog::window_settings(APP_ID, dialog.height));
        dialog.window = window;
        self.current = Some(dialog);
        themed
            .chain(open.map(Message::Shown))
            .chain(iced::widget::operation::focus(PASSWORD))
    }
    // A notice longer than the label line it replaces needs a taller window;
    // the compositor keeps a mapped window's size, so the prompt reopens. A
    // shorter notice afterwards shrinks the prompt back in place.
    fn refit(&mut self) -> Task<Message> {
        let needed = match self.current.as_ref() {
            Some(dialog) => self.needed(dialog, dialog.height),
            None => return Task::none(),
        };
        let Some(dialog) = self.current.as_mut() else {
            return Task::none();
        };
        match system_dialog::refit(needed, dialog.height) {
            Refit::Keep => Task::none(),
            Refit::Shrink(height) => {
                dialog.height = height;
                system_dialog::shrink(APP_ID, height)
            }
            Refit::Reopen(height) => {
                let (window, open) = window::open(system_dialog::window_settings(APP_ID, height));
                let previous = std::mem::replace(&mut dialog.window, window);
                dialog.height = height;
                dialog.gate = ArmGate::default();
                window::close(previous)
                    .chain(open.map(Message::Shown))
                    .chain(iced::widget::operation::focus(PASSWORD))
            }
        }
    }
    fn measured<'a>(&'a self, dialog: &'a Dialog, reader: &Reader) -> Element<'a, Message> {
        i18n::localizer().view(|| self.body(dialog, reader))
    }
    // A starting reader leaves room for its next line, so the prompt keeps its size.
    fn needed(&self, dialog: &Dialog, fallback: f32) -> f32 {
        let height = system_dialog::height(self.measured(dialog, &dialog.fingerprint), fallback);
        if dialog.fingerprint != Reader::Preparing {
            return height;
        }
        let touch = Reader::Listening(tr("shell-fingerprint-approval-touch").into());
        height.max(system_dialog::height(
            self.measured(dialog, &touch),
            fallback,
        ))
    }
    fn update(&mut self, message: Message) -> Task<Message> {
        // Typing aimed at another window must not reach a dialog that just took focus.
        if matches!(
            message,
            Message::Password(_) | Message::Submit | Message::NextIdentity
        ) && !self.current.as_ref().is_some_and(|d| d.gate.armed())
        {
            return Task::none();
        }
        match message {
            Message::Shown(window) => {
                if let Some(dialog) = self.current.as_mut().filter(|d| d.window == window) {
                    dialog.gate.shown(std::time::Instant::now());
                    return ArmGate::wake(Message::Armed);
                }
            }
            Message::Armed => {
                if let Some(dialog) = self.current.as_mut() {
                    dialog.offer_scan();
                }
            }
            Message::Agent(Event::Fingerprint { id, hint }) => {
                if let Some(dialog) = self.current.as_mut().filter(|d| d.request.id == id) {
                    dialog.fingerprint = match hint {
                        Some(hint) => Reader::Listening(hint),
                        None if dialog.checking || dialog.fingerprint == Reader::Absent => {
                            Reader::Absent
                        }
                        None => Reader::Unavailable,
                    };
                    return self.refit();
                }
            }
            Message::Appearance => {
                if self.current.is_some() {
                    let (theme, themed) = system_dialog::theme();
                    if theme != self.theme {
                        self.theme = theme;
                        return themed.chain(self.refit());
                    }
                }
            }
            Message::Agent(Event::Begin(request)) => {
                if self.current.is_some() {
                    self.waiting.push_back(request);
                    return Task::none();
                }
                return self.open(request);
            }
            Message::Agent(Event::Prompt { id, text, secret }) => {
                if let Some(dialog) = self.current.as_mut().filter(|d| d.request.id == id) {
                    dialog.prompt = Some((text, secret));
                    dialog.checking = false;
                    dialog.offer_scan();
                    return iced::widget::operation::focus(PASSWORD).chain(self.refit());
                }
            }
            Message::Agent(Event::Retry { id }) => {
                i18n::initialize();
                return self.update(Message::Agent(Event::Notice {
                    id,
                    text: tr("shell-that-password-is-not-correct-try-again").into(),
                    error: true,
                }));
            }
            Message::Agent(Event::Notice { id, text, error }) => {
                if let Some(dialog) = self.current.as_mut().filter(|d| d.request.id == id) {
                    dialog.notice = Some((text, error));
                    dialog.checking = false;
                    return self.refit();
                }
            }
            Message::Agent(Event::Done { id }) => {
                if self.current.as_ref().is_some_and(|d| d.request.id == id) {
                    let window = self.current.take().map(|d| d.window);
                    let close = window.map_or_else(Task::none, window::close);
                    let next = match self.waiting.pop_front() {
                        Some(request) => self.open(request),
                        None => Task::none(),
                    };
                    return close.chain(next);
                }
                self.waiting.retain(|r| r.id != id);
            }
            Message::Agent(Event::Unavailable(error)) => eprintln!("enzimos-polkit-agent: {error}"),
            Message::Password(text) => {
                if let Some(dialog) = self.current.as_mut() {
                    dialog.password =
                        SecretText::new(text.expose_secret().chars().take(512).collect());
                }
            }
            Message::Submit => {
                if let Some(dialog) = self.current.as_mut()
                    && dialog.prompt.is_some()
                    && !dialog.checking
                    && !dialog.password.is_empty()
                {
                    dialog.checking = true;
                    dialog.notice = None;
                    send(Command::Answer {
                        id: dialog.request.id,
                        text: std::mem::replace(
                            &mut dialog.password,
                            SecretText::new(String::new()),
                        ),
                    });
                }
            }
            Message::Cancel => {
                if let Some(dialog) = &self.current {
                    send(Command::Cancel {
                        id: dialog.request.id,
                    });
                }
            }
            Message::NextIdentity => {
                if let Some(dialog) = self.current.as_mut()
                    && dialog.request.identities.len() > 1
                    && !dialog.checking
                {
                    let people = &dialog.request.identities;
                    let at = people.iter().position(|p| p.uid == dialog.uid).unwrap_or(0);
                    dialog.uid = people[(at + 1) % people.len()].uid;
                    dialog.prompt = None;
                    dialog.requested = false;
                    dialog.fingerprint = dialog.expected_reader();
                    dialog.password = SecretText::new(String::new());
                    dialog.notice = None;
                    send(Command::Identity {
                        id: dialog.request.id,
                        uid: dialog.uid,
                    });
                }
            }
            Message::Closed(window) => {
                if self.current.as_ref().is_some_and(|d| d.window == window) {
                    return self.update(Message::Cancel);
                }
            }
            // Restore field focus when the compositor returns focus to the dialog.
            Message::Focused(window) => {
                if let Some(dialog) = self.current.as_mut().filter(|d| d.window == window) {
                    let focus = iced::widget::operation::focus(PASSWORD);
                    if dialog.gate.focused(std::time::Instant::now()) {
                        return Task::batch([focus, ArmGate::wake(Message::Armed)]);
                    }
                    return focus;
                }
            }
        }
        Task::none()
    }
    fn view(&self, window: window::Id) -> Element<'_, Message> {
        let Some(dialog) = self.current.as_ref().filter(|d| d.window == window) else {
            return Space::new().into();
        };
        system_dialog::surface(
            self.measured(dialog, &dialog.fingerprint),
            &self.theme.palette,
        )
    }
    fn body<'a>(&'a self, dialog: &'a Dialog, reader: &Reader) -> Element<'a, Message> {
        let palette = &self.theme.palette;
        let person = dialog
            .request
            .identities
            .iter()
            .find(|p| p.uid == dialog.uid);
        let name = person.map_or_else(
            || tr("shell-administrator").to_owned(),
            |p| p.display.clone(),
        );
        let login = person.map_or("", |p| p.name.as_str());
        let avatar = enzimos_shell::default_avatar::element(
            login,
            &name,
            enzimos_shell::default_avatar::account_picture(login),
            palette.is_dark(),
            32.0,
            1.0,
        );
        let mut names = column![
            enz_text(name.clone())
                .weight_rung(enzui_theme::WeightRung::Semibold)
                .single_line_elided()
                .into_element()
        ];
        // The account name, when the display name does not already say it.
        if let Some(account) = person.map(|p| p.name.clone()).filter(|n| *n != name) {
            names = names.push(
                enz_text(account)
                    .size(TextSize::Footnote)
                    .muted_on(palette.surface)
                    .single_line_elided()
                    .into_element(),
            );
        }
        let mut who = row![avatar, names.width(Length::Fill)]
            .spacing(10)
            .align_y(Alignment::Center);
        if reader.offered() {
            let icon = enzui_widgets::icon::enz_icon("fingerprint-pattern").size(22.0);
            who = who.push(
                if *reader == Reader::Preparing {
                    icon.opacity(0.4)
                } else {
                    icon
                }
                .into_element(),
            );
        }
        if dialog.request.identities.len() > 1 {
            who = who.push(
                enz_button(tr("shell-switch"), Message::NextIdentity)
                    .kind(ButtonKind::Plain)
                    .enabled(!dialog.checking)
                    .into_element(),
            );
        }
        let (question, secret): (String, bool) = match &dialog.prompt {
            Some((text, secret)) => {
                let text = text.trim_end_matches(':').trim();
                (
                    if text.is_empty() || text.eq_ignore_ascii_case("password") {
                        enzimos_shell::i18n::current().text("shell-password")
                    } else {
                        text.to_owned()
                    },
                    *secret,
                )
            }
            None => (enzimos_shell::i18n::current().text("shell-password"), true),
        };
        let placeholder = if reader.text().is_some() {
            tr("shell-password")
        } else {
            ""
        };
        let input = enz_text_field("", placeholder, dialog.password.expose_secret(), |text| {
            Message::Password(SecretText::new(text))
        })
        .secure(secret)
        .on_submit(Message::Submit)
        .id(PASSWORD.into())
        .enabled(dialog.prompt.is_some() && !dialog.checking);
        let note = match &dialog.notice {
            Some((notice, true)) => Note::Error(notice),
            Some((notice, false)) => Note::Info(notice),
            None => reader.text().map_or(Note::None, Note::Info),
        };
        let ready = dialog.prompt.is_some() && !dialog.checking && !dialog.password.is_empty();
        system_dialog::body(
            [
                system_dialog::header("lock-keyhole", tr("shell-authentication-required")),
                system_dialog::message(
                    if dialog.request.message.is_empty() {
                        tr("shell-an-application-wants-to-make-a-change-that-needs-an-administrator")
                            .to_owned()
                    } else {
                        dialog.request.message.clone()
                    },
                    palette,
                ),
                who.into(),
                system_dialog::field(&question, note, input, palette),
            ],
            system_dialog::actions(
                None,
                [
                    enz_button(enzimos_shell::i18n::tr("shell-cancel"), Message::Cancel)
                        .kind(ButtonKind::Secondary)
                        .id("authentication-cancel".into())
                        .into_element(),
                    enz_button(
                        if dialog.checking {
                            enzimos_shell::i18n::tr("shell-checking")
                        } else {
                            enzimos_shell::i18n::tr("shell-authenticate")
                        },
                        Message::Submit,
                    )
                    .kind(ButtonKind::Accent)
                    .id("authentication-submit".into())
                    .enabled(ready)
                    .into_element(),
                ],
            ),
        )
    }
    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            if self.current.is_some() {
                iced::time::every(std::time::Duration::from_millis(500))
                    .map(|_| Message::Appearance)
            } else {
                Subscription::none()
            },
            Subscription::run(agent).map(Message::Agent),
            window::close_requests().map(Message::Closed),
            window::events().filter_map(|(id, event)| {
                matches!(event, window::Event::Focused).then_some(Message::Focused(id))
            }),
            iced::event::listen_with_interest(
                iced::event::Interest::KEYBOARD,
                |event, status, _| unhandled_key(&event, status),
            ),
        ])
    }
}

const PASSWORD: &str = "authentication-password";

// Only the focused password field takes text or submits; a key nothing handled can
// only cancel.
fn unhandled_key(event: &iced::Event, status: iced::event::Status) -> Option<Message> {
    match (event, status) {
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
                    eprintln!("enzimos-polkit-agent: {error}");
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
            .title(|_: &App, _| tr("shell-authentication-required").to_owned())
            .theme(|app: &App, _| app.theme.iced_theme())
            .subscription(App::subscription),
        enzui_widgets::app_setup::AppServices::default()
            .localizer(enzimos_shell::i18n::localizer().clone()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use enzimos_shell::arm_delay::ARM_DELAY;
    use iced::keyboard::{Key, Location, Modifiers, key};
    use std::time::Instant;

    fn prompting() -> App {
        let mut app = App {
            current: None,
            waiting: VecDeque::new(),
            theme: EnzTheme::dark(),
        };
        let _ = app.open(AuthRequest {
            id: 7,
            action: "org.example.change".into(),
            message: String::new(),
            identities: Vec::new(),
            preferred: rustix::process::getuid().as_raw(),
            supports_scan: true,
            fingerprint: true,
        });
        let dialog = app.current.as_mut().unwrap();
        dialog.prompt = Some(("Password:".into(), true));
        app
    }

    fn press(key: Key, text: Option<&str>) -> iced::Event {
        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
            location: Location::Standard,
            modifiers: Modifiers::empty(),
            text: text.map(Into::into),
            repeat: false,
        })
    }

    #[test]
    fn password_takes_only_focused_input_once_armed() {
        let mut app = prompting();
        let _ = app.update(Message::Password(SecretText::new("typed-elsewhere".into())));
        app.current.as_mut().unwrap().gate.shown(Instant::now());
        let _ = app.update(Message::Password(SecretText::new("typed-elsewhere".into())));
        assert!(app.current.as_ref().unwrap().password.is_empty());

        app.current.as_mut().unwrap().gate = ArmGate::default();
        app.current
            .as_mut()
            .unwrap()
            .gate
            .shown(Instant::now().checked_sub(ARM_DELAY).unwrap());
        let unhandled = |app: &mut App, event: iced::Event| {
            if let Some(message) = unhandled_key(&event, iced::event::Status::Ignored) {
                let _ = app.update(message);
            }
        };
        unhandled(&mut app, press(Key::Character("x".into()), Some("x")));
        assert!(app.current.as_ref().unwrap().password.is_empty());

        let _ = app.update(Message::Password(SecretText::new("secret".into())));
        unhandled(&mut app, press(Key::Named(key::Named::Enter), Some("\r")));
        let dialog = app.current.as_ref().unwrap();
        assert!(dialog.password.expose_secret() == "secret" && !dialog.checking);

        let _ = app.update(Message::Submit);
        let dialog = app.current.as_ref().unwrap();
        assert!(dialog.password.is_empty() && dialog.checking);
    }

    #[test]
    fn an_allowed_fingerprint_shows_at_once_and_claims_to_listen_only_when_ready() {
        let mut app = prompting();
        let shown = |app: &App| app.current.as_ref().unwrap().fingerprint.clone();
        assert_eq!(shown(&app), Reader::Preparing);
        let hint = |hint: Option<&str>| {
            Message::Agent(Event::Fingerprint {
                id: 7,
                hint: hint.map(Into::into),
            })
        };
        let _ = app.update(hint(Some("touch")));
        assert_eq!(shown(&app), Reader::Listening("touch".into()));
        let _ = app.update(hint(None));
        assert_eq!(shown(&app), Reader::Unavailable);
    }
}
