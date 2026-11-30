use enzui_core::form::SecretText;
use enzui_shell::{
    i18n::tr,
    system_settings::enzimos::{Backend, Refusal},
};
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    checkbox::enz_checkbox,
    secure_field::enz_secure_field,
    text::{TextSize, enz_text},
};
use iced::{
    Element, Task,
    widget::{column, row},
};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Setup {
    password: Option<SecretText>,
    pin: Option<SecretText>,
    confirmation: Option<SecretText>,
    use_pin: bool,
    reveal: bool,
    preparing: bool,
    busy: bool,
    done: bool,
    error: Option<Refusal>,
}

#[derive(Clone, Debug)]
pub(crate) enum Message {
    Available(Option<bool>),
    Preparing(bool),
    Password(SecretText),
    UsePin(bool),
    Pin(SecretText),
    ConfirmPin(SecretText),
    Reveal,
    Apply,
    Applied(Result<(), Refusal>),
    Dismiss,
}

pub(super) fn query() -> Task<Message> {
    Task::perform(
        async {
            for attempt in 0..5 {
                if let Some(backend) = Backend::connect().await
                    && let Ok(status) = backend.query("disk-unlock").await
                {
                    return if status["available"] == true && status["mode"] == "passphrase" {
                        Some(recovery_preparing().await)
                    } else {
                        None
                    };
                }
                if attempt < 4 {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
            None
        },
        Message::Available,
    )
}

async fn recovery_jobs() -> zbus::Result<bool> {
    use zbus::zvariant::OwnedObjectPath;

    type Job = (
        u32,
        String,
        String,
        String,
        OwnedObjectPath,
        OwnedObjectPath,
    );
    let bus = zbus::Connection::system().await?;
    let reply = bus
        .call_method(
            Some("org.freedesktop.systemd1"),
            "/org/freedesktop/systemd1",
            Some("org.freedesktop.systemd1.Manager"),
            "ListJobs",
            &(),
        )
        .await?;
    let jobs: Vec<Job> = reply.body().deserialize()?;
    Ok(jobs.iter().any(|(_, unit, _, _, _, _)| {
        matches!(
            unit.as_str(),
            "enzimos-recovery-image.service" | "enzimos-recovery-env-publish.service"
        )
    }))
}

async fn recovery_preparing() -> bool {
    tokio::time::timeout(Duration::from_secs(2), recovery_jobs())
        .await
        .is_ok_and(|result| result.unwrap_or(false))
}

fn poll_recovery() -> Task<Message> {
    Task::perform(
        async {
            tokio::time::sleep(Duration::from_secs(3)).await;
            recovery_preparing().await
        },
        Message::Preparing,
    )
}

impl Setup {
    pub(super) fn new(preparing: bool) -> (Self, Task<Message>) {
        let task = if preparing {
            poll_recovery()
        } else {
            Task::none()
        };
        (
            Self {
                preparing,
                ..Self::default()
            },
            task,
        )
    }

    pub(super) fn busy(&self) -> bool {
        self.busy
    }

    fn password(&self) -> &str {
        self.password.as_ref().map_or("", SecretText::expose_secret)
    }

    fn pin(&self) -> &str {
        self.pin.as_ref().map_or("", SecretText::expose_secret)
    }

    fn confirmation(&self) -> &str {
        self.confirmation
            .as_ref()
            .map_or("", SecretText::expose_secret)
    }

    fn valid(&self) -> bool {
        let password = self.password();
        let pin = self.pin();
        (1..=1000).contains(&password.len())
            && !password.chars().any(char::is_control)
            && (!self.use_pin
                || ((4..=16).contains(&pin.len())
                    && pin.bytes().all(|byte| byte.is_ascii_digit())
                    && pin == self.confirmation()))
    }

    pub(super) fn update(&mut self, event: Message) -> Task<Message> {
        match event {
            Message::Preparing(preparing) => {
                self.preparing = preparing;
                if preparing {
                    return poll_recovery();
                }
            }
            Message::Applied(result) => {
                self.busy = false;
                self.done = result.is_ok();
                self.error = result.err();
            }
            Message::Password(text) => self.password = Some(text),
            Message::UsePin(use_pin) => {
                self.use_pin = use_pin;
                self.pin = None;
                self.confirmation = None;
            }
            Message::Pin(text) => self.pin = Some(text),
            Message::ConfirmPin(text) => self.confirmation = Some(text),
            Message::Reveal => self.reveal = !self.reveal,
            Message::Apply if !self.preparing && !self.busy && !self.done && self.valid() => {
                if let Some(password) = self.password.take() {
                    let pin = self.pin.take();
                    self.confirmation = None;
                    let mode = if self.use_pin { "pin" } else { "tpm" };
                    self.reveal = false;
                    self.busy = true;
                    self.error = None;
                    return Task::perform(
                        async move {
                            let backend = Backend::connect().await.ok_or(Refusal::Unavailable)?;
                            let status = backend
                                .set_disk_unlock(mode, &password, pin.as_ref())
                                .await?;
                            if status["available"] == true && status["mode"] == mode {
                                Ok(())
                            } else {
                                Err(Refusal::Uncertain)
                            }
                        },
                        Message::Applied,
                    );
                }
            }
            _ => {}
        }
        Task::none()
    }

    pub(super) fn view(&self) -> Element<'_, Message> {
        let mut page = column![
            enz_text(tr("welcome-tpm-title")).size(TextSize::Title1),
            enz_text(tr(if self.done {
                "welcome-tpm-done"
            } else {
                "welcome-tpm-description"
            })),
        ]
        .spacing(16);
        if self.done {
            return page
                .push(
                    enz_button(tr("welcome-tpm-continue"), Message::Dismiss)
                        .kind(ButtonKind::Accent)
                        .into_element(),
                )
                .into();
        }
        if self.preparing {
            return page
                .push(enz_text(tr("welcome-tpm-preparing")))
                .push(
                    enz_button(tr("welcome-tpm-later"), Message::Dismiss)
                        .kind(ButtonKind::Secondary)
                        .into_element(),
                )
                .into();
        }
        if self.busy {
            return page.push(enz_text(tr("shell-disk-unlock-applying"))).into();
        }
        if let Some(error) = &self.error {
            page = page.push(enz_text(error.message()));
            if error.is_uncertain() {
                return page
                    .push(enz_text(tr("welcome-tpm-settings")))
                    .push(
                        enz_button(tr("welcome-tpm-continue"), Message::Dismiss)
                            .kind(ButtonKind::Accent)
                            .into_element(),
                    )
                    .into();
            }
        }
        page = page
            .push(
                enz_secure_field(
                    self.password(),
                    |text| Message::Password(SecretText::new(text)),
                    self.reveal,
                    Message::Reveal,
                )
                .label(tr("shell-disk-unlock-passphrase"))
                .into_element(),
            )
            .push(
                enz_checkbox(self.use_pin, tr("welcome-tpm-use-pin"), Message::UsePin)
                    .into_element(),
            );
        if self.use_pin {
            page = page
                .push(
                    enz_secure_field(
                        self.pin(),
                        |text| Message::Pin(SecretText::new(text)),
                        self.reveal,
                        Message::Reveal,
                    )
                    .label(tr("shell-disk-unlock-new-pin"))
                    .into_element(),
                )
                .push(
                    enz_secure_field(
                        self.confirmation(),
                        |text| Message::ConfirmPin(SecretText::new(text)),
                        self.reveal,
                        Message::Reveal,
                    )
                    .label(tr("welcome-tpm-confirm-pin"))
                    .into_element(),
                );
        }
        page.push(
            row![
                enz_button(tr("welcome-tpm-later"), Message::Dismiss)
                    .kind(ButtonKind::Secondary)
                    .into_element(),
                enz_button(tr("shell-disk-unlock-authorize"), Message::Apply)
                    .kind(ButtonKind::Accent)
                    .enabled(self.valid())
                    .into_element(),
            ]
            .spacing(8),
        )
        .into()
    }
}
