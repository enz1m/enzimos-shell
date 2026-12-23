// SPDX-License-Identifier: MIT
//! The window that makes, replaces or checks the disk recovery key.
use super::{Message as System, Parent, SettingsApp, disk_unlock};
use enzimos_key_page::{Page, Texts, Unavailable};
use enzimos_shell::{
    compositor::Compositor,
    i18n::{self, tr},
    session_activity,
    system_settings::SystemSettings,
};
use enzui_core::form::SecretText;
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    modal_host::ModalHostEvent,
    secure_field::enz_secure_field,
    text::{TextAlign, TextSize, TextTone, enz_text},
};
use iced::{
    Alignment, Element, Length, Subscription, Task,
    widget::{Space, column, container, qr_code, row},
};
use serde_json::Value;
use std::{
    sync::{Arc, Weak},
    time::Duration,
};
use zeroize::Zeroizing;

const GROUPS: usize = 6;
const LETTERS: usize = 4;
/// Capital letters and digits that are hard to confuse on paper.
const ALPHABET: &[u8; 27] = b"ABCDEFGHJKMNPQRSTUWXYZ34679";

const FIELD: &str = "recovery-key-field";
const ROW: &str = "disk-unlock-recovery-key";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Passphrase,
    Key,
    Check,
    Right,
}

/// The page that saves the key on a phone. It is only served once the person asks for its code.
#[derive(Default)]
enum Phone {
    #[default]
    Closed,
    Starting,
    Open(Arc<Page>, qr_code::Data),
    /// It ended by itself, after a phone sent the form, too many wrong codes or its time.
    Ended {
        sent: bool,
    },
    Refused(NoPhone),
}

/// Why no phone gets the key.
#[derive(Clone, Copy, Debug)]
pub(in crate::settings_app) enum NoPhone {
    /// Its zones would drop the phone's request, and Settings opens no port for it.
    Firewall,
    Network(Unavailable),
}

impl NoPhone {
    fn text(self) -> &'static str {
        tr(match self {
            Self::Firewall => "shell-recovery-key-phone-firewall",
            Self::Network(Unavailable::OpenWifi) => "shell-recovery-key-phone-open-wifi",
            Self::Network(Unavailable::Unreachable) => "shell-recovery-key-phone-unreachable",
        })
    }
}

struct Window {
    step: Step,
    /// The disk already has a recovery key.
    replaces: bool,
    /// What is in the field: the passphrase, or a recovery key to check.
    typed: Option<SecretText>,
    passphrase: Option<SecretText>,
    key: Option<SecretText>,
    /// The entry's name on a phone, different for every key.
    entry: String,
    phone: Phone,
    reveal: bool,
    busy: bool,
    error: Option<String>,
}

impl Window {
    fn new(step: Step, replaces: bool) -> Self {
        Self {
            step,
            replaces,
            typed: None,
            passphrase: None,
            key: None,
            entry: String::new(),
            phone: Phone::Closed,
            reveal: false,
            busy: false,
            error: None,
        }
    }

    fn ready(&self) -> bool {
        !self.busy
            && self.typed.as_ref().is_some_and(|typed| {
                let typed = typed.expose_secret();
                (1..=1000).contains(&typed.len()) && !typed.chars().any(char::is_control)
            })
    }
}

#[derive(Default)]
pub(super) struct State {
    window: Option<Window>,
    /// Captures of the screen leave Settings out.
    private: bool,
}

impl State {
    pub(super) fn close(&mut self) {
        self.window = None;
        if std::mem::take(&mut self.private)
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(async {
                // The last frame with the key is off the screen by then.
                tokio::time::sleep(Duration::from_millis(500)).await;
                if let Ok(compositor) = Compositor::from_environment() {
                    let _ = compositor.hide_from_captures(false).await;
                }
            });
        }
    }
}

#[derive(Clone, Debug)]
pub(in crate::settings_app) enum Message {
    Open,
    MakeNew,
    Typed(SecretText),
    Reveal,
    Submit,
    Confirmed(Result<Value, String>),
    Checked(Result<Value, String>),
    /// Whether captures of the screen leave this window out.
    Private(bool),
    PhoneShow,
    PhoneStarted(Result<Arc<Page>, NoPhone>),
    PhoneEnded(Weak<Page>, bool),
    /// The person left the computer, or it goes to sleep.
    Away,
    Print,
    Printed(Result<(), String>),
    Use,
    Used(Result<Value, String>),
    Close,
    Host(ModalHostEvent),
}

fn send(message: Message) -> Parent {
    Parent::System(System::DiskUnlock(disk_unlock::Message::Recovery(message)))
}

fn focus() -> Task<Parent> {
    iced::widget::operation::focus(iced::widget::Id::new(FIELD))
}

/// A new key, and a label for the phone's copy that tells nothing about the key.
fn generate() -> std::io::Result<(SecretText, String)> {
    let mut source = std::fs::File::open("/dev/urandom")?;
    let mut key = random(&mut source, GROUPS)?;
    loop {
        let label = random(&mut source, 1)?;
        if !key.contains(label.as_str()) {
            return Ok((
                SecretText::new(std::mem::take(&mut *key)),
                label.as_str().to_owned(),
            ));
        }
    }
}

fn random(source: &mut impl std::io::Read, groups: usize) -> std::io::Result<Zeroizing<String>> {
    // Bytes past the last whole multiple of the alphabet would favour its first letters.
    const FAIR: usize = 256 - 256 % ALPHABET.len();
    let length = groups * (LETTERS + 1) - 1;
    let mut text = Zeroizing::new(String::with_capacity(length));
    let mut byte = Zeroizing::new([0u8; 1]);
    while text.len() < length {
        source.read_exact(&mut *byte)?;
        let value = usize::from(byte[0]);
        if value < FAIR {
            if text.len() % (LETTERS + 1) == LETTERS {
                text.push('-');
            }
            text.push(char::from(ALPHABET[value % ALPHABET.len()]));
        }
    }
    Ok(text)
}

fn computer() -> String {
    let name = std::fs::read_to_string("/etc/hostname").unwrap_or_default();
    name.trim().to_owned()
}

/// Runs blocking `work` on a thread that doesn't hold up closing the window.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (done, result) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || done.send(work()));
    result.await.ok()
}

fn start_phone(entry: String, key: SecretText) -> Task<Parent> {
    let text = |key| tr(key).to_owned();
    let texts = Texts {
        lang: i18n::current().locale().to_string(),
        enter_code: text("shell-recovery-key-phone-enter"),
        next: text("shell-next"),
        wrong_code: text("shell-recovery-key-phone-wrong"),
        scan_again: text("shell-recovery-key-phone-rescan"),
        title: text("shell-recovery-key"),
        intro: text("shell-recovery-key-phone-intro"),
        name_label: text("shell-name"),
        name: entry,
        key_label: text("shell-recovery-key"),
        button: text("shell-recovery-key-phone-save"),
        sent: text("shell-recovery-key-phone-check"),
    };
    Task::perform(
        blocking(move || {
            let filtered = std::process::Command::new("systemctl")
                .args(["is-active", "--quiet", "firewalld.service"])
                .status()
                .is_ok_and(|status| status.success());
            if filtered {
                return Err(NoPhone::Firewall);
            }
            let program = std::env::current_exe().map_err(Unavailable::from);
            program
                .map(|settings| settings.with_file_name("enzimos-key-page"))
                .and_then(|program| Page::start(&program, &texts, key.expose_secret()))
                .map(Arc::new)
                .map_err(NoPhone::Network)
        }),
        |page| {
            let page = page.unwrap_or(Err(NoPhone::Network(Unavailable::Unreachable)));
            send(Message::PhoneStarted(page))
        },
    )
}

/// Keeps the key out of crash dumps. The kernel then doesn't start the program that writes them.
/// A process that isn't dumpable would hide from the compositor and the portals.
fn without_crash_dumps() -> bool {
    use rustix::process::{Resource, Rlimit, setrlimit};
    let limit = Rlimit {
        current: Some(1),
        maximum: Some(1),
    };
    setrlimit(Resource::Core, limit).is_ok()
}

async fn hidden_from_captures() -> bool {
    match Compositor::from_environment() {
        Ok(compositor) => compositor.hide_from_captures(true).await.is_ok(),
        Err(_) => false,
    }
}

/// Reports when the session is locked or left, or the computer goes to sleep.
fn away() -> Subscription<Parent> {
    let left = session_activity::subscription()
        .filter_map(|state| (state != session_activity::State::Active).then_some(()));
    Subscription::batch([left, Subscription::run(sleeping)]).map(|()| send(Message::Away))
}

fn sleeping() -> impl iced::futures::Stream<Item = ()> {
    iced::stream::channel(1, async |mut output| {
        use iced::futures::{SinkExt as _, StreamExt as _};
        let signals = async {
            let connection = zbus::Connection::system().await.ok()?;
            let name = "org.freedesktop.login1";
            let manager = zbus::Proxy::new(
                &connection,
                name,
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
            )
            .await
            .ok()?;
            manager.receive_signal("PrepareForSleep").await.ok()
        };
        if let Some(mut signals) = signals.await {
            while signals.next().await.is_some() {
                let _ = output.send(()).await;
            }
        }
        std::future::pending::<()>().await;
    })
}

async fn request(
    system: SystemSettings,
    action: &'static str,
    secret: SecretText,
    key: Option<SecretText>,
) -> Result<Value, String> {
    let backend = system
        .enzimos()
        .await
        .ok_or_else(|| tr("shell-the-system-service-is-unavailable").to_owned())?;
    backend
        .set_disk_unlock(action, &secret, key.as_ref())
        .await
        .map_err(|error| error.message())
}

/// One A4 page with the key. The standard PDF fonts only cover Western letters, so the page is
/// in English where the translation needs others.
fn sheet(key: &str, computer: &str) -> Zeroizing<Vec<u8>> {
    use std::io::Write as _;

    let translated = [
        tr("shell-recovery-key"),
        tr("shell-recovery-key-has"),
        tr("shell-recovery-key-save-detail"),
    ];
    let words = if translated.iter().all(|line| latin(line).is_some()) {
        translated
    } else {
        [
            "Recovery key",
            "Opens this disk if you forget the passphrase.",
            "Keep it away from this computer.",
        ]
    };
    let mut page = Zeroizing::new(Vec::with_capacity(4096));
    let mut line = |font: &str, size: u8, y: u16, text: &str| {
        page.extend_from_slice(format!("BT /{font} {size} Tf 72 {y} Td (").as_bytes());
        page.extend(latin(text).unwrap_or_default());
        page.extend_from_slice(b") Tj ET\n");
    };
    line("B", 22, 740, &format!("enzimOS: {}", words[0]));
    line("R", 12, 712, computer);
    line("M", 22, 656, key);
    line("R", 12, 612, words[1]);
    line("R", 12, 594, words[2]);

    let mut pdf = Zeroizing::new(Vec::with_capacity(8192));
    pdf.extend_from_slice(b"%PDF-1.4\n");
    let mut offsets = Vec::new();
    let font =
        |name| format!("<</Type/Font/Subtype/Type1/BaseFont/{name}/Encoding/WinAnsiEncoding>>");
    for (index, object) in [
        "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_owned(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Contents 7 0 R\
         /Resources<</Font<</R 4 0 R/B 5 0 R/M 6 0 R>>>>>>"
            .to_owned(),
        font("Helvetica"),
        font("Helvetica-Bold"),
        font("Courier-Bold"),
    ]
    .into_iter()
    .enumerate()
    {
        offsets.push(pdf.len());
        let _ = write!(pdf, "{} 0 obj\n{object}\nendobj\n", index + 1);
    }
    offsets.push(pdf.len());
    let _ = write!(pdf, "7 0 obj\n<</Length {}>>\nstream\n", page.len());
    pdf.extend_from_slice(&page);
    pdf.extend_from_slice(b"endstream\nendobj\n");
    let table = pdf.len();
    let _ = write!(pdf, "xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1);
    for offset in &offsets {
        let _ = write!(pdf, "{offset:010} 00000 n \n");
    }
    let _ = write!(
        pdf,
        "trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{table}\n%%EOF\n",
        offsets.len() + 1
    );
    pdf
}

/// `text` as a PDF string in the page's encoding, or `None` when it has letters outside it.
fn latin(text: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(text.len());
    for letter in text.chars() {
        let byte = match letter {
            '’' => 0x92,
            '“' => 0x93,
            '”' => 0x94,
            '„' => 0x84,
            '…' => 0x85,
            '–' => 0x96,
            '\u{a0}'..='\u{ff}' | ' '..='~' => u8::try_from(u32::from(letter)).ok()?,
            _ => return None,
        };
        if matches!(byte, b'(' | b')' | b'\\') {
            bytes.push(b'\\');
        }
        bytes.push(byte);
    }
    Some(bytes)
}

impl SettingsApp {
    /// The row that opens the window, once the system service can manage the key.
    pub(super) fn recovery_key_row(&self) -> Option<Element<'_, Parent>> {
        let exists = self.system.disk_unlock.has_recovery_key()?;
        Some(
            crate::settings_app::settings_row(tr("shell-recovery-key"))
                .icon("life-buoy")
                .subtitle(tr(if exists {
                    "shell-recovery-key-has"
                } else {
                    "shell-recovery-key-none"
                }))
                .subtitle_wrap(true)
                .enabled(self.system_writes_allowed() && self.controls_live())
                .id(ROW.into())
                .action(
                    tr(if exists {
                        "shell-recovery-key-check"
                    } else {
                        "shell-recovery-key-create"
                    }),
                    send(Message::Open),
                )
                .into_element(),
        )
    }

    pub(super) fn recovery_key_event(&mut self, message: Message) -> Task<Parent> {
        let system = self.system_backend();
        let exists = self.system.disk_unlock.has_recovery_key();
        let writable = self.system_writes_allowed() && self.controls_live();
        let state = &mut self.system.disk_unlock.recovery;
        if let (Message::Open, Some(exists), true) = (&message, exists, writable) {
            state.window = Some(Window::new(
                if exists {
                    Step::Check
                } else {
                    Step::Passphrase
                },
                exists,
            ));
            return focus();
        }
        let Some(window) = &mut state.window else {
            return Task::none();
        };
        match message {
            Message::MakeNew if !window.busy => {
                *window = Window::new(Step::Passphrase, true);
                return focus();
            }
            Message::Typed(text) if !window.busy => {
                window.typed = Some(text);
                window.error = None;
            }
            Message::Reveal => window.reveal = !window.reveal,
            Message::Submit if window.ready() => {
                let Some(typed) = window.typed.clone() else {
                    return Task::none();
                };
                window.error = None;
                window.busy = true;
                return match window.step {
                    Step::Passphrase => {
                        Task::perform(request(system, "check-passphrase", typed, None), |result| {
                            send(Message::Confirmed(result))
                        })
                    }
                    _ => Task::perform(
                        request(system, "check-recovery-key", typed, None),
                        |result| send(Message::Checked(result)),
                    ),
                };
            }
            Message::Confirmed(Ok(_)) if window.step == Step::Passphrase => {
                window.busy = false;
                if without_crash_dumps() {
                    window.busy = true;
                    state.private = true;
                    return Task::perform(hidden_from_captures(), |hidden| {
                        send(Message::Private(hidden))
                    });
                }
                window.error = Some(tr("shell-recovery-key-not-made").to_owned());
            }
            Message::Private(hidden) if window.step == Step::Passphrase => {
                window.busy = false;
                match generate() {
                    Ok((key, label)) if hidden => {
                        window.passphrase = window.typed.take();
                        window.key = Some(key);
                        window.entry = ["enzimOS", &computer(), &label]
                            .join(" ")
                            .replace("  ", " ");
                        window.step = Step::Key;
                    }
                    _ => window.error = Some(tr("shell-recovery-key-not-made").to_owned()),
                }
            }
            Message::Checked(Ok(_)) if window.step == Step::Check => {
                *window = Window::new(Step::Right, true);
            }
            Message::Confirmed(Err(error)) | Message::Checked(Err(error)) => {
                window.busy = false;
                window.error = Some(error);
                return focus();
            }
            Message::PhoneShow if !matches!(window.phone, Phone::Starting | Phone::Open(..)) => {
                if let Some(key) = window.key.clone() {
                    window.phone = Phone::Starting;
                    return start_phone(window.entry.clone(), key);
                }
            }
            Message::PhoneStarted(page) if matches!(window.phone, Phone::Starting) => {
                let started = page.and_then(|page| {
                    let code = qr_code::Data::new(page.link())
                        .map_err(|_| NoPhone::Network(Unavailable::Unreachable))?;
                    Ok((page, code))
                });
                let (page, code) = match started {
                    Ok(started) => started,
                    Err(why) => {
                        window.phone = Phone::Refused(why);
                        return Task::none();
                    }
                };
                let (end, ended) = (page.end(), Arc::downgrade(&page));
                window.phone = Phone::Open(page, code);
                return Task::perform(blocking(end), move |sent| {
                    send(Message::PhoneEnded(ended.clone(), sent.unwrap_or(false)))
                });
            }
            Message::Away => window.phone = Phone::Closed,
            Message::PhoneEnded(ended, sent) => {
                if let Phone::Open(page, _) = &window.phone
                    && std::ptr::eq(Arc::as_ptr(page), ended.as_ptr())
                {
                    window.phone = Phone::Ended { sent };
                }
            }
            Message::Print if !window.busy => {
                if let Some(key) = &window.key {
                    let page = sheet(key.expose_secret(), &computer());
                    window.error = None;
                    return Task::perform(
                        async move {
                            enzimos_shell::system_settings::backup_recovery::print_private(
                                &page,
                                tr("shell-recovery-key"),
                            )
                            .await
                            .map_err(|_| tr("shell-recovery-key-not-printed").to_owned())
                        },
                        |result| send(Message::Printed(result)),
                    );
                }
            }
            Message::Printed(Err(error)) => window.error = Some(error),
            Message::Use if !window.busy => {
                if let (Some(passphrase), Some(key)) = (&window.passphrase, &window.key) {
                    window.busy = true;
                    window.error = None;
                    return Task::perform(
                        request(
                            system,
                            "set-recovery-key",
                            passphrase.clone(),
                            Some(key.clone()),
                        ),
                        |result| send(Message::Used(result)),
                    );
                }
            }
            Message::Used(result) => {
                window.busy = false;
                match result {
                    Ok(_) => state.close(),
                    // The key stays on screen: it may already be the one that works.
                    Err(error) => window.error = Some(error),
                }
                return self.read_disk_unlock(true);
            }
            // A sent key can already be in the disk's header, so its window stays until the answer.
            Message::Close | Message::Host(ModalHostEvent::Dismissed(_)) if !window.busy => {
                state.close();
            }
            Message::Host(event) => {
                return enzui_widgets::modal_host::focus_wrap_operation(event)
                    .map_or_else(Task::none, iced::advanced::widget::operate);
            }
            _ => {}
        }
        Task::none()
    }

    pub(in crate::settings_app) fn recovery_key_subscription(&self) -> Subscription<Parent> {
        let shown = self.system.disk_unlock.recovery.window.as_ref();
        if shown.is_some_and(|window| window.step == Step::Key) {
            away()
        } else {
            Subscription::none()
        }
    }

    pub(in crate::settings_app) fn recovery_key_dialog(&self) -> Option<Element<'_, Parent>> {
        let window = self.system.disk_unlock.recovery.window.as_ref()?;
        let (title, detail) = match window.step {
            Step::Passphrase if window.replaces => (
                "shell-recovery-key-replace-title",
                "shell-recovery-key-create-detail",
            ),
            Step::Passphrase => (
                "shell-recovery-key-create-title",
                "shell-recovery-key-create-detail",
            ),
            Step::Key => (
                "shell-recovery-key-save-title",
                "shell-recovery-key-save-detail",
            ),
            Step::Check => (
                "shell-recovery-key-check-title",
                "shell-recovery-key-check-detail",
            ),
            Step::Right => ("shell-recovery-key-check-title", "shell-recovery-key-works"),
        };
        let mut content = column![
            enz_text(tr(title)).size(TextSize::Title3),
            enz_text(tr(detail))
                .size(TextSize::Callout)
                .tone(TextTone::Muted)
                .wrap(true),
        ]
        .spacing(12);
        content = match window.step {
            Step::Passphrase | Step::Check => content.push(field(window)),
            Step::Key => content.push(key_card(window)),
            Step::Right => content,
        };
        if window.step == Step::Key
            && let Some(error) = &window.error
        {
            content = content.push(
                enz_text(error.as_str())
                    .size(TextSize::Footnote)
                    .tone(TextTone::Danger)
                    .wrap(true),
            );
        }
        Some(
            enzui_widgets::modal_surface::enz_modal_surface(content.push(buttons(window)).into())
                .width(if window.step == Step::Key {
                    600.0
                } else {
                    520.0
                })
                .padding(22.0)
                .on_dismiss(|| send(Message::Close))
                .close_label(tr("shell-cancel"))
                .into_element(),
        )
    }
}

fn field(window: &Window) -> Element<'_, Parent> {
    let check = window.step == Step::Check;
    let mut field = enz_secure_field(
        window.typed.as_ref().map_or("", SecretText::expose_secret),
        |text| send(Message::Typed(SecretText::new(text))),
        window.reveal,
        send(Message::Reveal),
    )
    .label(tr(if check {
        "shell-recovery-key"
    } else {
        "shell-disk-unlock-current-passphrase"
    }))
    .id(FIELD.into())
    .enabled(!window.busy)
    .on_submit(send(Message::Submit));
    if check {
        field = field.description(tr("shell-recovery-key-check-hint"));
    }
    if let Some(error) = &window.error {
        field = field.error(error.as_str());
    }
    field.into_element()
}

fn key_card(window: &Window) -> Element<'_, Parent> {
    let key = window.key.as_ref().map_or("", SecretText::expose_secret);
    let mut lines = column![].spacing(12).align_x(Alignment::Center);
    let mut line = row![].spacing(20);
    for (index, group) in key.split('-').enumerate() {
        if index > 0 && index % 3 == 0 {
            lines = lines.push(std::mem::replace(&mut line, row![].spacing(20)));
        }
        line = line.push(
            enz_text(group)
                .size_px(24.0)
                .font_role(enzui_theme::FontRole::Monospace),
        );
    }
    column![
        enzui_widgets::card::enz_card(
            row![container(lines.push(line)).center_x(Length::Fill)]
                .push(phone_code(window))
                .spacing(16)
                .align_y(Alignment::Center)
                .padding([12, 0]),
        )
        .into_element(),
        enz_text(tr(if window.replaces {
            "shell-recovery-key-replace-note"
        } else {
            "shell-recovery-key-create-note"
        }))
        .size(TextSize::Footnote)
        .tone(TextTone::Muted)
        .wrap(true),
    ]
    .spacing(12)
    .into()
}

/// The code that saves the key on a phone.
fn phone_code(window: &Window) -> Element<'_, Parent> {
    let caption = |text| {
        enz_text(text)
            .size(TextSize::Footnote)
            .tone(TextTone::Muted)
            .wrap(true)
            .align(TextAlign::Center)
    };
    let entry = enz_text(enzimos_shell::tr!(
        "shell-recovery-key-phone-entry", "name" => window.entry.replace(' ', "\u{a0}")
    ))
    .size(TextSize::Footnote)
    .wrap(true)
    .align(TextAlign::Center);
    let show = |label| {
        enz_button(tr(label), send(Message::PhoneShow))
            .kind(ButtonKind::Secondary)
            .icon("qr-code")
            .id("recovery-key-phone-show".into())
            .enabled(!matches!(window.phone, Phone::Starting))
    };
    let content = match &window.phone {
        Phone::Closed | Phone::Starting => column![
            caption(tr("shell-recovery-key-phone-about")),
            show("shell-recovery-key-phone-show")
        ],
        Phone::Refused(why) => column![caption(why.text()), show("shell-recovery-key-phone-show")],
        Phone::Open(page, code) => {
            let (first, last) = page.code().split_at(3);
            column![
                container(iced::widget::qr_code(code).total_size(160.0).style(|_| {
                    qr_code::Style {
                        cell: iced::Color::BLACK,
                        background: iced::Color::WHITE,
                    }
                }))
                .padding(6)
                .style(|_| container::Style::default()
                    .background(iced::Color::WHITE)
                    .border(iced::Border::default().rounded(8))),
                caption(tr("shell-recovery-key-scan")),
                caption(tr("shell-recovery-key-phone-then")),
                enz_text(format!("{first}\u{2009}{last}"))
                    .size_px(24.0)
                    .font_role(enzui_theme::FontRole::Monospace),
                entry,
            ]
        }
        Phone::Ended { sent } => column![entry]
            .push(sent.then(|| caption(tr("shell-recovery-key-phone-check"))))
            .push(show("shell-recovery-key-scan-again")),
    };
    content
        .spacing(8)
        .width(220)
        .align_x(Alignment::Center)
        .into()
}

fn buttons(window: &Window) -> Element<'_, Parent> {
    let cancel = enz_button(tr("shell-cancel"), send(Message::Close))
        .kind(ButtonKind::Secondary)
        .id("recovery-key-cancel".into())
        .enabled(!window.busy);
    let confirm = |label, message, enabled| {
        enz_button(tr(label), send(message))
            .kind(ButtonKind::Accent)
            .id("recovery-key-confirm".into())
            .enabled(enabled)
    };
    let space = Space::new().width(Length::Fill);
    match window.step {
        Step::Passphrase => row![
            space,
            cancel,
            confirm("shell-next", Message::Submit, window.ready())
        ],
        Step::Key => row![
            enz_button(tr("shell-print-2"), send(Message::Print))
                .kind(ButtonKind::Secondary)
                .icon("printer")
                .id("recovery-key-print".into())
                .enabled(!window.busy),
            space,
            cancel,
            confirm("shell-recovery-key-use", Message::Use, !window.busy)
        ],
        Step::Check => row![
            enz_button(tr("shell-recovery-key-lost"), send(Message::MakeNew))
                .kind(ButtonKind::Ghost)
                .id("recovery-key-lost".into())
                .enabled(!window.busy),
            space,
            cancel,
            confirm(
                "shell-recovery-key-check-now",
                Message::Submit,
                window.ready()
            )
        ],
        Step::Right => row![space, confirm("shell-done", Message::Close, true)],
    }
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}
