//! The enzUI GnuPG pinentry: asks for passphrases and confirmations for
//! gpg-agent in the desktop's own dialog. Without a Wayland display it hands
//! the conversation to the terminal pinentry.
use enzui_core::theme_file::integration::{ThemeEvent, ThemeIntegration, ThemeIntegrationConfig};
use enzui_security::secret::SecretText;
use enzui_shell::{
    arm_delay::ArmGate,
    i18n::{self, tr},
    pinentry::{Answer, Kind, Request, Session, Step},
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
use std::{
    io::{BufRead, Read, Write},
    sync::{Mutex, OnceLock},
};

const PASSPHRASE: &str = "pinentry-passphrase";
const REPEAT: &str = "pinentry-repeat";
const MAX_SECRET: usize = 4096;

// Where the dialog's result goes: the thread holding the Assuan conversation.
static ANSWERS: OnceLock<Mutex<std::sync::mpsc::Sender<Answer>>> = OnceLock::new();
fn answer(answer: Answer) {
    if let Some(sender) = ANSWERS.get() {
        let _ = sender
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .send(answer);
    }
}

#[derive(Debug, Clone)]
enum Message {
    Ask(Box<Request>),
    Passphrase(SecretText),
    Repeat(SecretText),
    Reveal,
    Submit,
    Decline,
    Cancel,
    Closed(window::Id),
    Focused(window::Id),
    Shown(window::Id),
    Armed,
    CapsLock(bool),
    Theme(Box<ThemeEvent>),
}

struct Dialog {
    request: Request,
    window: window::Id,
    passphrase: SecretText,
    repeat: SecretText,
    revealed: bool,
    gate: ArmGate,
}

impl Dialog {
    fn mismatch(&self) -> bool {
        self.request.texts.repeat.is_some()
            && !self.repeat.is_empty()
            && self.passphrase.expose_secret() != self.repeat.expose_secret()
    }
    fn ready(&self) -> bool {
        match self.request.kind {
            Kind::Passphrase => {
                self.passphrase.expose_secret().len() <= MAX_SECRET
                    && (self.request.texts.repeat.is_none()
                        || self.passphrase.expose_secret() == self.repeat.expose_secret())
            }
            Kind::Confirm { .. } | Kind::Message => true,
        }
    }
    fn height(&self) -> f32 {
        let lines = self
            .request
            .texts
            .description
            .as_deref()
            .map_or(1, |d| d.lines().count().clamp(1, 8)) as f32;
        let fields = match self.request.kind {
            Kind::Passphrase => 1.0 + f32::from(u8::from(self.request.texts.repeat.is_some())),
            Kind::Confirm { .. } | Kind::Message => 0.0,
        };
        190.0 + 22.0 * lines + 76.0 * fields
    }
}

// A gpg button label without its mnemonic marks: `_` marks the next
// letter and `__` is a literal underscore.
fn label(text: Option<&str>, fallback: &'static str) -> String {
    let Some(text) = text else {
        return fallback.to_owned();
    };
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '_' {
            if chars.peek() == Some(&'_') {
                chars.next();
                out.push('_');
            }
        } else {
            out.push(c);
        }
    }
    out
}

struct App {
    current: Option<Dialog>,
    caps_lock: bool,
    themes: ThemeIntegration,
}

fn mode() -> EnzThemeMode {
    let light = enzui_shell::settings::Store::from_environment()
        .and_then(|s| s.load().ok())
        .is_some_and(|s| s.light);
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
        themes.set_mode_override(Some(mode()));
        (
            Self {
                current: None,
                caps_lock: false,
                themes,
            },
            boot.map(|event| Message::Theme(Box::new(event))),
        )
    }
    fn tokens(&self) -> &EnzTheme {
        self.themes.theme()
    }
    fn open(&mut self, request: Request) -> Task<Message> {
        let mut dialog = Dialog {
            request,
            window: window::Id::unique(),
            passphrase: SecretText::new(String::new()),
            repeat: SecretText::new(String::new()),
            revealed: false,
            gate: ArmGate::default(),
        };
        let (window, open) = window::open(window::Settings {
            size: iced::Size::new(460.0, dialog.height()),
            resizable: false,
            decorations: false,
            exit_on_close_request: false,
            platform_specific: window::settings::PlatformSpecific {
                application_id: "dev.enzui.Pinentry".into(),
                ..Default::default()
            },
            ..Default::default()
        });
        dialog.window = window;
        let focus = match dialog.request.kind {
            Kind::Passphrase => iced::widget::operation::focus(PASSPHRASE),
            Kind::Confirm { .. } | Kind::Message => iced::widget::operation::focus("pinentry-ok"),
        };
        self.current = Some(dialog);
        open.map(Message::Shown).chain(focus)
    }
    fn finish(&mut self, result: Answer) -> Task<Message> {
        let Some(dialog) = self.current.take() else {
            return Task::none();
        };
        answer(result);
        window::close(dialog.window)
    }
    fn update(&mut self, message: Message) -> Task<Message> {
        // Typing aimed at another window must not reach a dialog that just took focus.
        if matches!(
            message,
            Message::Passphrase(_) | Message::Repeat(_) | Message::Submit | Message::Decline
        ) && !self.current.as_ref().is_some_and(|d| d.gate.armed())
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
            Message::Ask(request) => {
                let request = *request;
                if self.current.is_some() {
                    // gpg-agent waits for each answer, so this cannot happen;
                    // refuse rather than answer for the wrong dialog.
                    answer(Answer::Cancelled);
                } else {
                    return self.open(request);
                }
            }
            Message::Passphrase(text) => {
                if let Some(d) = self.current.as_mut() {
                    d.passphrase =
                        SecretText::new(text.expose_secret().chars().take(MAX_SECRET).collect());
                }
            }
            Message::Repeat(text) => {
                if let Some(d) = self.current.as_mut() {
                    d.repeat =
                        SecretText::new(text.expose_secret().chars().take(MAX_SECRET).collect());
                }
            }
            Message::Reveal => {
                if let Some(d) = self.current.as_mut() {
                    d.revealed = !d.revealed;
                }
            }
            Message::Submit => {
                if let Some(d) = self.current.as_mut().filter(|d| d.ready()) {
                    let result = match d.request.kind {
                        Kind::Passphrase => Answer::Passphrase(std::mem::replace(
                            &mut d.passphrase,
                            SecretText::new(String::new()),
                        )),
                        Kind::Confirm { .. } | Kind::Message => Answer::Confirmed,
                    };
                    return self.finish(result);
                }
            }
            Message::Decline => {
                if self
                    .current
                    .as_ref()
                    .is_some_and(|d| matches!(d.request.kind, Kind::Confirm { one_button: false }))
                {
                    return self.finish(Answer::NotConfirmed);
                }
            }
            Message::Cancel => {
                let result = match self.current.as_ref().map(|d| &d.request.kind) {
                    Some(Kind::Message) => Answer::Confirmed,
                    _ => Answer::Cancelled,
                };
                return self.finish(result);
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
            Message::Focused(window) => {
                if let Some(d) = self.current.as_mut().filter(|d| d.window == window) {
                    let focus = iced::widget::operation::focus(PASSPHRASE);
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
    fn view(&self, id: window::Id) -> Element<'_, Message> {
        i18n::localizer().view(|| {
            let Some(d) = self.current.as_ref().filter(|d| d.window == id) else {
                return Space::new().into();
            };
            let texts = &d.request.texts;
            let palette = self.tokens().palette.clone();
            let title = texts
                .title
                .clone()
                .unwrap_or_else(|| tr("shell-pinentry-title").to_owned());
            let mut body = column![
                row![
                    container(enz_icon("key-round").size(24.0).into_element())
                        .center_x(40)
                        .center_y(40),
                    enz_text(title)
                        .size(TextSize::Title3)
                        .weight_rung(enzui_theme::WeightRung::Semibold)
                        .width(Length::Fill)
                        .into_element(),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            ]
            .spacing(14);
            if let Some(description) = &texts.description {
                body = body.push(
                    enz_text(description.clone())
                        .muted_on(palette.surface)
                        .width(Length::Fill)
                        .into_element(),
                );
            }
            if d.request.kind == Kind::Passphrase {
                let prompt = texts
                    .prompt
                    .as_deref()
                    .map(|p| p.trim_end_matches(':').trim().to_owned())
                    .filter(|p| {
                        !p.is_empty()
                            && !p.eq_ignore_ascii_case("passphrase")
                            && !p.eq_ignore_ascii_case("pin")
                    })
                    .unwrap_or_else(|| tr("shell-pinentry-passphrase").to_owned());
                let mut field = enz_text_field(prompt, "", d.passphrase.expose_secret(), |s| {
                    Message::Passphrase(SecretText::new(s))
                })
                .secure(!d.revealed)
                .id(PASSPHRASE.into());
                if texts.repeat.is_none() {
                    field = field.on_submit(Message::Submit);
                }
                if let Some(error) = &texts.error {
                    field = field.error(error.clone());
                } else if self.caps_lock {
                    field = field.description(tr("shell-caps-lock-is-on"));
                }
                body = body.push(field.into_element());
                if let Some(repeat) = &texts.repeat {
                    let repeat = Some(repeat.trim_end_matches(':').trim().to_owned())
                        .filter(|r| !r.is_empty())
                        .unwrap_or_else(|| tr("shell-pinentry-repeat").to_owned());
                    let mut field = enz_text_field(repeat, "", d.repeat.expose_secret(), |s| {
                        Message::Repeat(SecretText::new(s))
                    })
                    .secure(!d.revealed)
                    .id(REPEAT.into())
                    .on_submit(Message::Submit);
                    if d.mismatch() {
                        field = field.error(
                            texts
                                .repeat_error
                                .clone()
                                .unwrap_or_else(|| tr("shell-pinentry-mismatch").to_owned()),
                        );
                    }
                    body = body.push(field.into_element());
                }
            }
            let mut buttons = row![].spacing(8).align_y(Alignment::Center);
            if d.request.kind == Kind::Passphrase {
                buttons = buttons.push(
                    enz_button(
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
                    .into_element(),
                );
            }
            buttons = buttons.push(Space::new().width(Length::Fill));
            if d.request.kind != Kind::Message
                && d.request.kind != (Kind::Confirm { one_button: true })
            {
                buttons = buttons.push(
                    enz_button(
                        label(texts.cancel.as_deref(), tr("shell-cancel")),
                        Message::Cancel,
                    )
                    .kind(ButtonKind::Secondary)
                    .id("pinentry-cancel".into())
                    .into_element(),
                );
            }
            if let (Kind::Confirm { one_button: false }, Some(not_ok)) =
                (&d.request.kind, &texts.not_ok)
            {
                buttons = buttons.push(
                    enz_button(label(Some(not_ok), tr("shell-cancel")), Message::Decline)
                        .kind(ButtonKind::Secondary)
                        .into_element(),
                );
            }
            buttons = buttons.push(
                enz_button(
                    label(texts.ok.as_deref(), tr("shell-pinentry-ok")),
                    Message::Submit,
                )
                .enabled(d.ready())
                .id("pinentry-ok".into())
                .into_element(),
            );
            body = body.push(Space::new().height(Length::Fill)).push(buttons);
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
            Subscription::run(conversation).map(|request| Message::Ask(Box::new(request))),
            self.themes
                .subscription()
                .map(|event| Message::Theme(Box::new(event))),
            window::close_requests().map(Message::Closed),
            window::events().filter_map(|(id, event)| {
                matches!(event, window::Event::Focused).then_some(Message::Focused(id))
            }),
            iced::event::listen_with_interest(
                iced::event::Interest::KEYBOARD,
                |event, status, _| match (&event, status) {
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
                },
            ),
        ])
    }
}

// Holds the Assuan conversation on stdin and stdout, and yields each dialog.
fn conversation() -> impl iced::futures::Stream<Item = Request> {
    iced::stream::channel(1, async move |mut output| {
        use iced::futures::SinkExt;
        let (asks, mut asked) = tokio::sync::mpsc::channel::<Request>(1);
        let (answers, answered) = std::sync::mpsc::channel();
        let _ = ANSWERS.set(Mutex::new(answers));
        std::thread::spawn(move || {
            let stdin = std::io::stdin();
            let mut stdout = std::io::stdout().lock();
            let mut session = Session::default();
            let mut send = |text: &str| {
                let _ = writeln!(stdout, "{text}");
                let _ = stdout.flush();
            };
            send("OK Pleased to meet you");
            let mut line = String::new();
            let mut input = stdin.lock();
            loop {
                line.clear();
                match (&mut input)
                    .take(pinentry_line_limit())
                    .read_line(&mut line)
                {
                    Ok(0) | Err(_) => std::process::exit(0),
                    Ok(_) => {}
                }
                match session.handle(&line) {
                    Step::Reply(reply) if reply.is_empty() => {}
                    Step::Reply(reply) => send(&reply),
                    Step::Bye(reply) => {
                        send(&reply);
                        std::process::exit(0);
                    }
                    Step::Ask(request) => {
                        let request = *request;
                        if asks.blocking_send(request.clone()).is_err() {
                            std::process::exit(0);
                        }
                        let result = answered.recv().unwrap_or(Answer::Cancelled);
                        send(&Session::answer(&request, result));
                    }
                }
            }
        });
        while let Some(request) = asked.recv().await {
            if output.send(request).await.is_err() {
                break;
            }
        }
    })
}

fn pinentry_line_limit() -> u64 {
    enzui_shell::pinentry::MAX_LINE as u64 + 2
}

// Without a desktop display the terminal pinentry asks instead.
fn terminal_fallback() {
    use std::os::unix::process::CommandExt;
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty()) {
        return;
    }
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    for program in ["/usr/bin/pinentry-curses", "/usr/bin/pinentry-tty"] {
        if std::path::Path::new(program).exists() {
            let error = std::process::Command::new(program).args(&args).exec();
            eprintln!("enzui-pinentry: {program}: {error}");
        }
    }
    std::process::exit(1);
}

fn main() -> iced::Result {
    terminal_fallback();
    i18n::initialize();
    enzui_widgets::app_setup::run_with_services(
        iced::daemon(App::new, App::update, App::view)
            .title(|_: &App, _| tr("shell-pinentry-title").to_owned())
            .theme(|app: &App, _| app.tokens().iced_theme())
            .subscription(App::subscription),
        enzui_widgets::app_setup::AppServices::default().localizer(i18n::localizer().clone()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mnemonic_marks_are_removed_from_gpg_labels() {
        assert_eq!(label(Some("_OK"), "x"), "OK");
        assert_eq!(label(Some("Do__not"), "x"), "Do_not");
        assert_eq!(label(None, "Cancel"), "Cancel");
    }

    #[test]
    fn a_new_passphrase_must_match_its_repeat() {
        let mut dialog = Dialog {
            request: Request {
                kind: Kind::Passphrase,
                texts: enzui_shell::pinentry::Texts {
                    repeat: Some("Repeat:".into()),
                    ..Default::default()
                },
            },
            window: window::Id::unique(),
            passphrase: SecretText::new("one".into()),
            repeat: SecretText::new("two".into()),
            revealed: false,
            gate: ArmGate::default(),
        };
        assert!(dialog.mismatch() && !dialog.ready());
        dialog.repeat = SecretText::new("one".into());
        assert!(dialog.ready());
    }
}
