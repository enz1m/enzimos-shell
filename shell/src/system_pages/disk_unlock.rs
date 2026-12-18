// SPDX-License-Identifier: MIT
use super::{Message as System, Parent, SettingsApp};
use enzui_core::form::SecretText;
use enzimos_shell::i18n::tr;
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    secure_field::enz_secure_field,
    text::{TextSize, enz_text},
};
use iced::{
    Element, Task,
    widget::{column, row},
};
use serde_json::Value;

const MAX_FAILED_READS: u8 = 5;
const RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::settings_app) enum Mode {
    Passphrase,
    Tpm,
    Pin,
}

impl Mode {
    fn wire(self) -> &'static str {
        match self {
            Self::Passphrase => "passphrase",
            Self::Tpm => "tpm",
            Self::Pin => "pin",
        }
    }

    fn label(self) -> &'static str {
        tr(match self {
            Self::Passphrase => "shell-disk-unlock-passphrase",
            Self::Tpm => "shell-disk-unlock-tpm",
            Self::Pin => "shell-disk-unlock-pin",
        })
    }

    fn from_status(value: &Value) -> Option<Self> {
        if value["available"] != true {
            return None;
        }
        [Self::Passphrase, Self::Tpm, Self::Pin]
            .into_iter()
            .find(|mode| value["mode"] == mode.wire())
    }
}

#[derive(Default)]
pub(super) struct DiskUnlock {
    status: Option<Value>,
    chosen: Option<Mode>,
    password: Option<SecretText>,
    pin: Option<SecretText>,
    reveal: bool,
    busy: bool,
    error: Option<String>,
    failed_reads: u8,
}
impl DiskUnlock {
    pub(super) fn available(&self) -> bool {
        self.status.as_ref().and_then(Mode::from_status).is_some()
    }

    pub(super) fn fell_back(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|status| status["passphrase_fallback"] == true)
    }
}

#[derive(Clone, Debug)]
pub(in crate::settings_app) enum Message {
    Status(Result<Value, String>),
    Retry,
    Choose(Mode),
    Password(SecretText),
    Pin(SecretText),
    Reveal,
    Cancel,
    Apply,
    Applied(Result<Value, String>),
}

fn send(message: Message) -> Parent {
    Parent::System(System::DiskUnlock(message))
}

impl SettingsApp {
    pub(in crate::settings_app) fn disk_unlock_leave(&mut self) {
        let _ = self.disk_unlock_event(Message::Cancel);
    }

    pub(super) fn read_disk_unlock(&mut self, force: bool) -> Task<Parent> {
        let state = &mut self.system.disk_unlock;
        if state.busy || (!force && state.status.is_some()) {
            return Task::none();
        }
        state.busy = true;
        let backend = self.system_backend();
        Task::perform(
            async move {
                let Some(backend) = backend.enzimos().await else {
                    return Ok(serde_json::json!({"available": false}));
                };
                backend
                    .query("disk-unlock")
                    .await
                    .map_err(|error| error.message())
            },
            |status| send(Message::Status(status)),
        )
    }

    pub(super) fn disk_unlock_event(&mut self, message: Message) -> Task<Parent> {
        let writable = self.system_writes_allowed();
        let state = &mut self.system.disk_unlock;
        match message {
            Message::Applied(Err(error)) => {
                state.busy = false;
                state.error = Some(error);
                return self.read_disk_unlock(true);
            }
            // Retry an initial read that races backend activation before exposing the page.
            Message::Status(Ok(status)) => {
                state.busy = false;
                state.failed_reads = 0;
                state.status = Some(status);
            }
            Message::Status(Err(_)) => {
                state.busy = false;
                if state.failed_reads < MAX_FAILED_READS {
                    state.failed_reads += 1;
                    return Task::perform(tokio::time::sleep(RETRY_DELAY), |()| {
                        send(Message::Retry)
                    });
                }
            }
            Message::Retry => return self.read_disk_unlock(false),
            Message::Applied(Ok(status)) => {
                state.busy = false;
                state.status = Some(status);
                state.error = None;
            }
            Message::Choose(mode) if writable && !state.busy => {
                state.chosen = Some(mode);
                state.password = None;
                state.pin = None;
                state.reveal = false;
                state.error = None;
            }
            Message::Password(text) => state.password = Some(text),
            Message::Pin(text) => state.pin = Some(text),
            Message::Reveal => state.reveal = !state.reveal,
            Message::Cancel => {
                state.chosen = None;
                state.error = None;
                state.password = None;
                state.pin = None;
                state.reveal = false;
            }
            Message::Apply if writable && !state.busy => {
                if let (Some(mode), Some(password)) = (state.chosen.take(), state.password.take()) {
                    let pin = state.pin.take();
                    state.reveal = false;
                    state.busy = true;
                    let system = self.system_backend();
                    return Task::perform(
                        async move {
                            let backend = system.enzimos().await.ok_or_else(|| {
                                tr("shell-the-system-service-is-unavailable").to_owned()
                            })?;
                            backend
                                .set_disk_unlock(mode.wire(), &password, pin.as_ref())
                                .await
                                .map_err(|error| error.message())
                        },
                        |result| send(Message::Applied(result)),
                    );
                }
            }
            _ => {}
        }
        Task::none()
    }

    pub(super) fn disk_unlock_panel(&self) -> Element<'_, Parent> {
        self.mark_setting("privacy-security/disk-unlock", self.disk_unlock_body())
    }

    fn disk_unlock_body(&self) -> Element<'_, Parent> {
        let state = &self.system.disk_unlock;
        let mut body = column![].spacing(16);
        if let Some(error) = &state.error {
            body = body.push(enz_text(error.as_str()));
        }
        let Some(current) = state.status.as_ref().and_then(Mode::from_status) else {
            let label = if state.busy {
                "shell-disk-unlock-loading"
            } else {
                "shell-disk-unlock-unavailable"
            };
            return body.push(enz_text(tr(label))).into();
        };
        body = body
            .push(enz_text(tr("shell-disk-unlock")).size(TextSize::Title2))
            .push(enz_text(
                enzimos_shell::tr!("shell-disk-unlock-current", "arg0" => current.label()),
            ));
        let lapis = state
            .status
            .as_ref()
            .is_some_and(|s| s["backend"] == "lapis-nv");
        if lapis {
            body = body.push(enz_text(tr("shell-disk-unlock-lapis")));
        }
        if state.fell_back() {
            body = body.push(enz_text(tr("shell-disk-unlock-fallback")));
        }
        if state.busy {
            return body.push(enz_text(tr("shell-disk-unlock-applying"))).into();
        }
        if !self.system_writes_allowed() {
            return body.into();
        }
        let mut choices = row![].spacing(8);
        for choice in [Mode::Passphrase, Mode::Tpm, Mode::Pin] {
            if lapis && choice == Mode::Pin {
                continue;
            }
            if choice != Mode::Passphrase || current != Mode::Passphrase {
                let kind = if state.chosen == Some(choice) {
                    ButtonKind::Accent
                } else {
                    ButtonKind::Secondary
                };
                choices = choices.push(
                    enz_button(choice.label(), send(Message::Choose(choice)))
                        .kind(kind)
                        .into_element(),
                );
            }
        }
        body = body.push(choices);
        if let Some(choice) = state.chosen {
            let password = state
                .password
                .as_ref()
                .map_or("", SecretText::expose_secret);
            body = body.push(
                enz_secure_field(
                    password,
                    |text| send(Message::Password(SecretText::new(text))),
                    state.reveal,
                    send(Message::Reveal),
                )
                .label(tr("shell-disk-unlock-passphrase"))
                .into_element(),
            );
            let mut valid =
                (1..=1000).contains(&password.len()) && !password.chars().any(char::is_control);
            if choice == Mode::Pin {
                let pin = state.pin.as_ref().map_or("", SecretText::expose_secret);
                valid &=
                    (4..=16).contains(&pin.len()) && pin.bytes().all(|byte| byte.is_ascii_digit());
                body = body.push(
                    enz_secure_field(
                        pin,
                        |text| send(Message::Pin(SecretText::new(text))),
                        state.reveal,
                        send(Message::Reveal),
                    )
                    .label(tr("shell-disk-unlock-new-pin"))
                    .into_element(),
                );
            }
            let mut actions = row![
                enz_button(tr("shell-cancel"), send(Message::Cancel))
                    .kind(ButtonKind::Secondary)
                    .into_element()
            ]
            .spacing(8);
            if valid {
                actions = actions.push(
                    enz_button(tr("shell-disk-unlock-authorize"), send(Message::Apply))
                        .kind(ButtonKind::Accent)
                        .into_element(),
                );
            }
            body = body.push(actions);
        }
        body.into()
    }
}
