//! Encrypted-drive passphrase dialog; prints the cleartext object and mount point after
//! success.
#![allow(
    clippy::print_stdout,
    reason = "This command writes its result or probe protocol to stdout; diagnostics use stderr."
)]

use enzimos_shell::arm_delay::ArmGate;
use enzimos_shell::i18n::{self, tr};
use enzimos_shell::system_dialog::{self, Note, Refit};
use enzimos_shell::tr;
use enzui_core::theme_file::integration::{ThemeEvent, ThemeIntegration};
use enzui_security::secret::SecretText;
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    text_field::enz_text_field,
};
use iced::{Element, Subscription, Task, window};

#[derive(Clone, Debug)]
enum Message {
    Passphrase(SecretText),
    Submit,
    Done(Result<(String, std::path::PathBuf), String>),
    Cancel,
    Opened(window::Id),
    Focused(window::Id),
    Armed,
    Closed(window::Id),
    Theme(Box<ThemeEvent>),
}

struct App {
    path: String,
    label: String,
    passphrase: SecretText,
    error: Option<String>,
    announced: bool,
    checking: bool,
    themes: ThemeIntegration,
    window: window::Id,
    height: f32,
    // Holds back only the Unlock button; typing and Enter work at once.
    gate: ArmGate,
}

impl App {
    fn new(path: String, label: String) -> (Self, Task<Message>) {
        let (themes, boot) = system_dialog::themes();
        let mut app = Self {
            path,
            label,
            passphrase: SecretText::new(String::new()),
            error: None,
            announced: false,
            checking: false,
            themes,
            window: window::Id::unique(),
            height: 0.0,
            gate: ArmGate::default(),
        };
        let open = app.open();
        let boot = boot.map(|event| Message::Theme(Box::new(event)));
        (app, Task::batch([boot, open]))
    }
    fn open(&mut self) -> Task<Message> {
        self.height = system_dialog::height(self.measured(), 260.0);
        let (window, open) = window::open(system_dialog::window_settings(
            "dev.enzim.DriveUnlock",
            self.height,
        ));
        self.window = window;
        self.gate = ArmGate::default();
        open.map(Message::Opened)
    }
    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Opened(window) => {
                if !std::mem::replace(&mut self.announced, true)
                    && std::env::var_os("ENZUI_DRIVE_READY").is_some()
                {
                    println!("ready");
                }
                let focus = iced::widget::operation::focus("drive-passphrase");
                if window != self.window {
                    return focus;
                }
                self.gate.shown(std::time::Instant::now());
                return Task::batch([focus, ArmGate::wake(Message::Armed)]);
            }
            Message::Focused(window) if window == self.window => {
                // An administrator prompt can go ahead of this one and hand the focus back.
                self.gate = ArmGate::default();
                self.gate.focused(std::time::Instant::now());
                return ArmGate::wake(Message::Armed);
            }
            Message::Focused(_) => {}
            Message::Armed => {}
            Message::Passphrase(text) => {
                self.passphrase = SecretText::new(text.expose_secret().chars().take(512).collect());
            }
            Message::Submit if !self.checking && !self.passphrase.is_empty() => {
                self.checking = true;
                self.error = None;
                let (path, passphrase) = (
                    self.path.clone(),
                    std::mem::replace(&mut self.passphrase, SecretText::new(String::new())),
                );
                return Task::perform(
                    async move { enzimos_shell::drives::unlock(&path, &passphrase).await },
                    Message::Done,
                );
            }
            Message::Submit => {}
            Message::Done(Ok((cleartext, mount))) => {
                println!("{cleartext} {}", mount.display());
                return iced::exit();
            }
            Message::Done(Err(error)) => {
                self.checking = false;
                self.error = Some(error);
                return iced::widget::operation::focus("drive-passphrase").chain(self.refit());
            }
            Message::Theme(event) => {
                let feed = system_dialog::change_theme(&mut self.themes, *event)
                    .map(|event| Message::Theme(Box::new(event)));
                return Task::batch([feed, self.refit()]);
            }
            Message::Cancel => return iced::exit(),
            Message::Closed(window) if window == self.window => return iced::exit(),
            Message::Closed(_) => {}
        }
        Task::none()
    }
    // The compositor keeps a mapped window's size, so an error longer than the
    // label line reopens the dialog taller, and a shorter one afterwards
    // shrinks it back in place.
    fn refit(&mut self) -> Task<Message> {
        let needed = system_dialog::height(self.measured(), self.height);
        match system_dialog::refit(needed, self.height) {
            Refit::Keep => Task::none(),
            Refit::Shrink(height) => {
                self.height = height;
                system_dialog::shrink("dev.enzim.DriveUnlock", height)
            }
            Refit::Reopen(_) => window::close(self.window).chain(self.open()),
        }
    }
    fn measured(&self) -> Element<'_, Message> {
        i18n::localizer().view(|| self.body())
    }
    fn view(&self, _: window::Id) -> Element<'_, Message> {
        system_dialog::surface(self.measured(), &self.themes.theme().palette)
    }
    fn body(&self) -> Element<'_, Message> {
        let palette = &self.themes.theme().palette;
        let input = enz_text_field("", "", self.passphrase.expose_secret(), |text| {
            Message::Passphrase(SecretText::new(text))
        })
        .secure(true)
        .on_submit(Message::Submit)
        .id("drive-passphrase".into())
        .enabled(!self.checking);
        let note = self.error.as_deref().map_or(Note::None, Note::Error);
        let ready = !self.checking && !self.passphrase.is_empty();
        system_dialog::body(
            [
                system_dialog::header(
                    "hard-drive",
                    tr!("shell-unlock-3", "arg0" => self.label.clone()),
                ),
                system_dialog::message(
                    tr("shell-this-drive-is-encrypted-enter-its-passphrase-to-open-it"),
                    palette,
                ),
                system_dialog::field(tr("shell-passphrase"), note, input, palette),
            ],
            system_dialog::actions(
                None,
                [
                    enz_button(enzimos_shell::i18n::tr("shell-cancel"), Message::Cancel)
                        .kind(ButtonKind::Secondary)
                        .id("drive-unlock-cancel".into())
                        .into_element(),
                    enz_button(
                        if self.checking {
                            enzimos_shell::i18n::tr("shell-unlocking")
                        } else {
                            enzimos_shell::i18n::tr("shell-unlock")
                        },
                        Message::Submit,
                    )
                    .kind(ButtonKind::Accent)
                    .id("drive-unlock-submit".into())
                    .enabled(ready && self.gate.armed())
                    .into_element(),
                ],
            ),
        )
    }
    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            system_dialog::theme_changes(&self.themes, true)
                .map(|event| Message::Theme(Box::new(event))),
            window::close_requests().map(Message::Closed),
            window::events().filter_map(|(id, event)| {
                matches!(event, window::Event::Focused).then_some(Message::Focused(id))
            }),
            iced::keyboard::listen().filter_map(|event| match event {
                iced::keyboard::Event::KeyPressed {
                    key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                    ..
                } => Some(Message::Cancel),
                _ => None,
            }),
        ])
    }
}

fn main() -> iced::Result {
    i18n::initialize();
    let mut args = std::env::args().skip(1);
    let (Some(path), label) = (args.next(), args.next()) else {
        eprintln!("usage: enzimos-drive-unlock <udisks block object> [name]");
        std::process::exit(2);
    };
    if !enzimos_shell::drives::block_object(&path) {
        eprintln!("enzimos-drive-unlock: not a UDisks2 block device");
        std::process::exit(2);
    }
    let label: String = label
        .unwrap_or_else(|| "drive".into())
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    enzui_widgets::app_setup::run_with_services(
        iced::daemon(
            move || App::new(path.clone(), label.clone()),
            App::update,
            App::view,
        )
        .title(|app: &App, _| tr!("shell-unlock-3", "arg0" => app.label.clone()))
        .theme(|app: &App, _| app.themes.theme().iced_theme())
        .subscription(App::subscription),
        enzui_widgets::app_setup::AppServices::default()
            .localizer(enzimos_shell::i18n::localizer().clone()),
    )
}
