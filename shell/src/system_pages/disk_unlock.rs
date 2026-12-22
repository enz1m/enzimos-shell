// SPDX-License-Identifier: MIT
use super::{Message as System, Parent, SettingsApp};
use enzimos_shell::i18n::tr;
use enzui_core::form::SecretText;
use enzui_widgets::{
    button::{ButtonKind, ButtonSize, enz_button},
    dialog_actions::dialog_action,
    modal_host::{ModalHostEvent, focus_wrap_operation},
    secure_field::enz_secure_field,
    task_dialog::enz_task_dialog,
    text::{TextSize, TextTone, enz_text},
};
use iced::{Element, Task, widget::column};
use serde_json::Value;

const MAX_FAILED_READS: u8 = 5;
const RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(2);

const AUTOMATIC_ROW: &str = "disk-unlock-automatic";
const PIN_ROW: &str = "disk-unlock-pin";
const PASSPHRASE: &str = "disk-unlock-passphrase";

fn focus(id: &'static str) -> Task<Parent> {
    iced::widget::operation::focus(iced::widget::Id::new(id))
}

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
    fn close(&mut self) {
        self.chosen = None;
        self.error = None;
        self.password = None;
        self.pin = None;
        self.reveal = false;
    }

    fn ready(&self) -> bool {
        let text = |secret: &Option<SecretText>, valid: fn(&str) -> bool| {
            secret
                .as_ref()
                .is_some_and(|secret| valid(secret.expose_secret()))
        };
        !self.busy
            && text(&self.password, valid_passphrase)
            && (self.chosen != Some(Mode::Pin) || text(&self.pin, valid_pin))
    }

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
    Host(ModalHostEvent),
    Apply,
    Applied(Result<Value, String>),
}

pub(in crate::settings_app) fn host(event: ModalHostEvent) -> Parent {
    send(Message::Host(event))
}

fn valid_passphrase(value: &str) -> bool {
    (1..=1000).contains(&value.len()) && !value.chars().any(char::is_control)
}

fn valid_pin(value: &str) -> bool {
    (4..=16).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn send(message: Message) -> Parent {
    Parent::System(System::DiskUnlock(message))
}

impl SettingsApp {
    pub(in crate::settings_app) fn disk_unlock_leave(&mut self) {
        self.system.disk_unlock.close();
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
                return Task::batch([self.read_disk_unlock(true), focus(PASSPHRASE)]);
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
                state.close();
            }
            Message::Choose(mode) if writable && !state.busy => {
                state.close();
                state.chosen = Some(mode);
                return focus(PASSPHRASE);
            }
            Message::Password(text) => state.password = Some(text),
            Message::Pin(text) => state.pin = Some(text),
            Message::Reveal => state.reveal = !state.reveal,
            // The change can't be taken back once it was sent, so its dialog stays.
            Message::Cancel | Message::Host(ModalHostEvent::Dismissed(_)) if !state.busy => {
                let pin = state.status.as_ref().and_then(Mode::from_status) == Some(Mode::Pin)
                    || state.chosen == Some(Mode::Pin);
                state.close();
                return focus(if pin { PIN_ROW } else { AUTOMATIC_ROW });
            }
            Message::Host(event) => {
                return focus_wrap_operation(event)
                    .map_or_else(Task::none, iced::advanced::widget::operate);
            }
            Message::Apply if writable && state.ready() => {
                if let (Some(mode), Some(password)) = (state.chosen, state.password.take()) {
                    let pin = state.pin.take();
                    state.reveal = false;
                    state.error = None;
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
        const ROUTE: &str = "privacy-security/disk-unlock";
        self.section_card_for(ROUTE, self.mark_setting(ROUTE, self.disk_unlock_rows()))
            .title(tr("shell-disk-unlock"))
            .description(tr("shell-disk-unlock-description"))
            .into_element()
    }

    fn disk_unlock_rows(&self) -> Element<'_, Parent> {
        let state = &self.system.disk_unlock;
        let Some(current) = state.status.as_ref().and_then(Mode::from_status) else {
            return if state.busy || state.status.is_none() {
                self.loading_row()
            } else {
                self.info_row(
                    "hard-drive",
                    tr("shell-disk-unlock-automatic"),
                    tr("shell-disk-unlock-unavailable"),
                )
            };
        };
        let automatic = current != Mode::Passphrase;
        let live = self.system_writes_allowed() && !state.busy && self.controls_live();
        let mut unlock = crate::settings_app::settings_row(tr("shell-disk-unlock-automatic"))
            .icon("hard-drive")
            .subtitle(tr(match current {
                _ if state.fell_back() => "shell-disk-unlock-automatic-failed",
                Mode::Tpm => "shell-disk-unlock-automatic-on",
                Mode::Pin => "shell-disk-unlock-automatic-pin",
                Mode::Passphrase => "shell-disk-unlock-automatic-off",
            }))
            .subtitle_wrap(true)
            .enabled(live)
            .id(AUTOMATIC_ROW.into())
            .switch(automatic, |on| {
                send(Message::Choose(if on {
                    Mode::Tpm
                } else {
                    Mode::Passphrase
                }))
            });
        if state.fell_back() {
            unlock = unlock.suffix(
                enz_button(
                    tr("shell-disk-unlock-set-up-again"),
                    send(Message::Choose(current)),
                )
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .enabled(live)
                .id("disk-unlock-repair".into()),
            );
        }
        let pin = crate::settings_app::settings_row(tr("shell-disk-unlock-ask-pin"))
            .icon("grid-3x3")
            .subtitle(tr(if automatic {
                "shell-disk-unlock-ask-pin-detail"
            } else {
                "shell-disk-unlock-ask-pin-needs"
            }))
            .subtitle_wrap(true)
            .enabled(live && automatic)
            .id(PIN_ROW.into())
            .switch(current == Mode::Pin, |on| {
                send(Message::Choose(if on { Mode::Pin } else { Mode::Tpm }))
            });
        let passphrase = crate::settings_app::settings_row(tr("shell-disk-unlock-passphrase"))
            .icon("key-round")
            .subtitle(tr(if automatic {
                "shell-disk-unlock-passphrase-backup"
            } else {
                "shell-disk-unlock-passphrase-used"
            }))
            .subtitle_wrap(true)
            .control(
                enz_text(tr("shell-disk-unlock-always-on"))
                    .size(TextSize::Footnote)
                    .tone(TextTone::Muted),
            );
        column![
            unlock.into_element(),
            pin.into_element(),
            passphrase.into_element()
        ]
        .into()
    }

    /// Confirms a change with the disk passphrase, and a new PIN where one is set.
    pub(in crate::settings_app) fn disk_unlock_dialog(&self) -> Option<Element<'_, Parent>> {
        let state = &self.system.disk_unlock;
        let current = state.status.as_ref().and_then(Mode::from_status)?;
        let chosen = state.chosen?;
        let (title, detail, confirm) = match chosen {
            Mode::Passphrase => (
                "shell-disk-unlock-off-title",
                "shell-disk-unlock-off-detail",
                "shell-disk-unlock-turn-off",
            ),
            Mode::Pin => (
                "shell-disk-unlock-pin-title",
                "shell-disk-unlock-confirm-detail",
                "shell-disk-unlock-set-pin",
            ),
            Mode::Tpm if current == Mode::Pin => (
                "shell-disk-unlock-pin-off-title",
                "shell-disk-unlock-pin-off-detail",
                "shell-disk-unlock-turn-off",
            ),
            Mode::Tpm if current == Mode::Tpm => (
                "shell-disk-unlock-again-title",
                "shell-disk-unlock-confirm-detail",
                "shell-disk-unlock-set-up-again",
            ),
            Mode::Tpm => (
                "shell-disk-unlock-on-title",
                "shell-disk-unlock-confirm-detail",
                "shell-disk-unlock-turn-on",
            ),
        };
        let mut password = enz_secure_field(
            state
                .password
                .as_ref()
                .map_or("", SecretText::expose_secret),
            |text| send(Message::Password(SecretText::new(text))),
            state.reveal,
            send(Message::Reveal),
        )
        .label(tr("shell-disk-unlock-current-passphrase"))
        .id(PASSPHRASE.into())
        .enabled(!state.busy)
        .on_submit(send(Message::Apply));
        if let Some(error) = &state.error {
            password = password.error(error.as_str());
        }
        let mut fields = column![password.into_element()].spacing(12);
        if chosen == Mode::Pin {
            fields = fields.push(
                enz_secure_field(
                    state.pin.as_ref().map_or("", SecretText::expose_secret),
                    |text| send(Message::Pin(SecretText::new(text))),
                    state.reveal,
                    send(Message::Reveal),
                )
                .label(tr("shell-disk-unlock-new-pin"))
                .id("disk-unlock-new-pin".into())
                .enabled(!state.busy)
                .on_submit(send(Message::Apply))
                .into_element(),
            );
        }
        if state.busy {
            fields = fields.push(
                enz_text(tr("shell-disk-unlock-applying"))
                    .size(TextSize::Footnote)
                    .tone(TextTone::Muted),
            );
        }
        Some(
            enz_task_dialog(tr(title))
                .subtitle(tr(detail))
                .content(fields)
                .action(
                    dialog_action(tr("shell-cancel"), send(Message::Cancel)).enabled(!state.busy),
                )
                .action(
                    dialog_action(tr(confirm), send(Message::Apply))
                        .kind(ButtonKind::Accent)
                        .enabled(state.ready()),
                )
                .into_surface(),
        )
    }
}
