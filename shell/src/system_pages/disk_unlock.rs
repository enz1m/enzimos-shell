// SPDX-License-Identifier: MIT
use super::{Message as System, Parent, SettingsApp};
use crate::settings_app::row_form::{OpenForm, RowForm};
use enzimos_shell::i18n::tr;
use enzui_core::form::SecretText;
use enzui_widgets::{
    button::{ButtonKind, ButtonSize, enz_button},
    secure_field::enz_secure_field,
    text::{TextSize, TextTone, enz_text},
    toggle::{SwitchGeometry, enz_toggle},
};
use iced::{Element, Task, widget::column};
use serde_json::Value;

const MAX_FAILED_READS: u8 = 5;
const RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(2);

const AUTOMATIC_ROW: &str = "disk-unlock-automatic";
const PIN_ROW: &str = "disk-unlock-pin";
const REPAIR: &str = "disk-unlock-repair";
const PASSPHRASE: &str = "disk-unlock-passphrase";
const CHANGE: &str = "disk-unlock-change-passphrase";

fn focus(id: &'static str) -> Task<Parent> {
    iced::widget::operation::focus(iced::widget::Id::new(id))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::settings_app) enum Mode {
    Passphrase,
    Tpm,
    Pin,
    /// Not a way to unlock: the form that replaces the passphrase.
    NewPassphrase,
}

impl Mode {
    fn wire(self) -> &'static str {
        match self {
            Self::Passphrase => "passphrase",
            Self::Tpm => "tpm",
            Self::Pin => "pin",
            Self::NewPassphrase => "set-passphrase",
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
    /// The new PIN, or the new passphrase.
    pin: Option<SecretText>,
    again: Option<SecretText>,
    reveal: bool,
    busy: bool,
    error: Option<String>,
    failed_reads: u8,
    pub(super) recovery: super::recovery_key::State,
}
impl DiskUnlock {
    fn close(&mut self) {
        self.chosen = None;
        self.error = None;
        self.password = None;
        self.pin = None;
        self.again = None;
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
            && match self.chosen {
                Some(Mode::Pin) => text(&self.pin, valid_pin),
                Some(Mode::NewPassphrase) => {
                    text(&self.pin, valid_passphrase) && self.again == self.pin
                }
                _ => true,
            }
    }

    /// The repeated passphrase is as long as the new one and still differs.
    fn mistyped(&self) -> bool {
        let text = |secret: &Option<SecretText>| {
            secret
                .as_ref()
                .map_or(0, |secret| secret.expose_secret().chars().count())
        };
        text(&self.again) > 0 && text(&self.again) >= text(&self.pin) && self.again != self.pin
    }

    /// The control that opened the form, by its id.
    fn opener(&self) -> Option<&'static str> {
        if self.chosen == Some(Mode::NewPassphrase) {
            return Some(CHANGE);
        }
        let current = self.status.as_ref().and_then(Mode::from_status)?;
        Some(match self.chosen? {
            chosen if chosen == current => REPAIR,
            Mode::Pin => PIN_ROW,
            Mode::Tpm if current == Mode::Pin => PIN_ROW,
            _ => AUTOMATIC_ROW,
        })
    }

    /// Whether the disk is encrypted, so there is something to show even when this start
    /// cannot change it.
    pub(super) fn applies(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|status| status["available"] == true || status["encrypted"] == true)
    }

    /// Whether the disk has a recovery key, or `None` while the system service can't manage one.
    pub(super) fn has_recovery_key(&self) -> Option<bool> {
        self.status.as_ref()?["recovery_key"].as_bool()
    }

    /// Whether the status is read, or its service doesn't answer.
    pub(super) fn settled(&self) -> bool {
        self.status.is_some() || self.failed_reads > 1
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
    Again(SecretText),
    Reveal,
    Cancel,
    Apply,
    Applied(Result<Value, String>),
    Recovery(super::recovery_key::Message),
}

/// The one thing that keeps automatic unlock from being set up.
fn unavailable_reason(status: &Value) -> &'static str {
    tr(match status["reason"].as_str() {
        Some("no-tpm") => "shell-disk-unlock-no-tpm",
        Some("signing-not-set-up") => "shell-disk-unlock-no-signing",
        Some("secure-boot-off") => "shell-disk-unlock-secure-boot-off",
        Some("boot-entry") => "shell-disk-unlock-not-this-start",
        Some("no-recovery-key") => "shell-disk-unlock-no-recovery-key",
        _ => "shell-disk-unlock-unavailable",
    })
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
        self.system.disk_unlock.recovery.close();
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
        if let Message::Recovery(message) = message {
            return self.recovery_key_event(message);
        }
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
            Message::Applied(Ok(_)) if state.chosen == Some(Mode::NewPassphrase) => {
                state.busy = false;
                state.close();
                return self.read_disk_unlock(true);
            }
            Message::Applied(Ok(status)) => {
                state.busy = false;
                state.status = Some(status);
                state.close();
            }
            Message::Choose(mode) if writable && !state.busy => {
                state.close();
                state.chosen = Some(mode);
            }
            Message::Password(text) => state.password = Some(text),
            Message::Pin(text) => state.pin = Some(text),
            Message::Again(text) => state.again = Some(text),
            Message::Reveal => state.reveal = !state.reveal,
            // The change can't be taken back once it was sent, so its form stays.
            Message::Cancel if !state.busy => state.close(),
            Message::Apply if writable && state.ready() => {
                if let (Some(mode), Some(password)) = (state.chosen, state.password.take()) {
                    // A wrong current secret must not cost the new passphrase typed twice.
                    let pin = if mode == Mode::NewPassphrase {
                        state.pin.clone()
                    } else {
                        state.pin.take()
                    };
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
        let Some(status) = state.status.as_ref() else {
            return self.loading_row();
        };
        let offered = Mode::from_status(status);
        let current = offered.unwrap_or(Mode::Passphrase);
        let automatic = current != Mode::Passphrase;
        let live = offered.is_some()
            && self.system_writes_allowed()
            && !state.busy
            && self.controls_live();
        let mut unlock = crate::settings_app::settings_row(tr("shell-disk-unlock-automatic"))
            .icon("hard-drive")
            .subtitle(match current {
                _ if offered.is_none() => unavailable_reason(status),
                _ if state.fell_back() => tr("shell-disk-unlock-automatic-failed"),
                Mode::Tpm => tr("shell-disk-unlock-automatic-on"),
                Mode::Pin => tr("shell-disk-unlock-automatic-pin"),
                Mode::Passphrase | Mode::NewPassphrase => tr("shell-disk-unlock-automatic-off"),
            })
            .subtitle_wrap(true);
        let opener = state.opener();
        let choose = move |on| {
            send(if opener == Some(AUTOMATIC_ROW) {
                Message::Cancel
            } else {
                Message::Choose(if on { Mode::Tpm } else { Mode::Passphrase })
            })
        };
        // Only the switch is dimmed when it can't be used, so the reason stays readable.
        unlock = if offered.is_none() {
            let size = crate::settings_app::settings_row_tokens();
            unlock.control(
                enz_toggle(false, "", choose)
                    .geometry(SwitchGeometry {
                        track_width: size.switch_width,
                        track_height: size.switch_height,
                        thumb: size.switch_thumb,
                        inset: 2.0,
                    })
                    .aria_label(tr("shell-disk-unlock-automatic"))
                    .enabled(false),
            )
        } else {
            unlock
                .enabled(live)
                .id(AUTOMATIC_ROW.into())
                .switch(automatic, choose)
        };
        if state.fell_back() {
            unlock = unlock.suffix(
                enz_button(
                    tr("shell-disk-unlock-set-up-again"),
                    send(Message::Choose(current)),
                )
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .enabled(live && opener != Some(REPAIR))
                .id(REPAIR.into()),
            );
        }
        let pin = crate::settings_app::settings_row(tr("shell-disk-unlock-ask-pin"))
            .icon("grid-3x3")
            .subtitle(tr(if automatic || offered.is_none() {
                "shell-disk-unlock-ask-pin-detail"
            } else {
                "shell-disk-unlock-ask-pin-needs"
            }))
            .subtitle_wrap(true)
            .enabled(live && automatic)
            .id(PIN_ROW.into())
            .switch(current == Mode::Pin, move |on| {
                send(if opener == Some(PIN_ROW) {
                    Message::Cancel
                } else {
                    Message::Choose(if on { Mode::Pin } else { Mode::Tpm })
                })
            });
        let passphrase = crate::settings_app::settings_row(tr("shell-disk-unlock-passphrase"))
            .icon("key-round")
            .subtitle(tr(if automatic {
                "shell-disk-unlock-passphrase-backup"
            } else {
                "shell-disk-unlock-passphrase-used"
            }))
            .subtitle_wrap(true);
        let passphrase = if state.has_recovery_key().is_some() {
            passphrase
                .id(CHANGE.into())
                .action(
                    tr("shell-change-2"),
                    send(if opener == Some(CHANGE) {
                        Message::Cancel
                    } else {
                        Message::Choose(Mode::NewPassphrase)
                    }),
                )
                .enabled(self.system_writes_allowed() && !state.busy && self.controls_live())
        } else {
            passphrase.control(
                enz_text(tr("shell-disk-unlock-always-on"))
                    .size(TextSize::Footnote)
                    .tone(TextTone::Muted),
            )
        };
        let (mut unlock, mut pin) = (unlock.into_element(), pin.into_element());
        let mut passphrase = passphrase.into_element();
        match opener {
            Some(CHANGE) => passphrase = self.disk_unlock_row_form(passphrase),
            Some(PIN_ROW) => pin = self.disk_unlock_row_form(pin),
            Some(_) => unlock = self.disk_unlock_row_form(unlock),
            None => {}
        }
        column![unlock, pin, passphrase]
            .push(self.recovery_key_row())
            .into()
    }

    pub(super) fn disk_unlock_form(&self) -> Option<OpenForm> {
        let state = &self.system.disk_unlock;
        let opener = state.opener()?;
        Some(OpenForm {
            name: format!("{opener}/{:?}", state.chosen),
            opener: opener.into(),
            busy: state.busy,
            close: send(Message::Cancel),
        })
    }

    /// Confirms a change with the disk passphrase, and a new PIN where one is set.
    fn disk_unlock_row_form<'a>(&'a self, row: Element<'a, Parent>) -> Element<'a, Parent> {
        let state = &self.system.disk_unlock;
        let current = state.status.as_ref().and_then(Mode::from_status);
        let Some(chosen) = state.chosen else {
            return row;
        };
        let (detail, confirm) = match chosen {
            Mode::Passphrase => ("shell-disk-unlock-off-detail", "shell-disk-unlock-turn-off"),
            Mode::NewPassphrase => ("shell-disk-unlock-change-detail", "shell-change"),
            Mode::Pin => (
                "shell-disk-unlock-confirm-detail",
                "shell-disk-unlock-set-pin",
            ),
            Mode::Tpm if current == Some(Mode::Pin) => (
                "shell-disk-unlock-pin-off-detail",
                "shell-disk-unlock-turn-off",
            ),
            Mode::Tpm if current == Some(Mode::Tpm) => (
                "shell-disk-unlock-confirm-detail",
                "shell-disk-unlock-set-up-again",
            ),
            Mode::Tpm => (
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
        .label(tr(if chosen == Mode::NewPassphrase {
            "shell-disk-unlock-current-secret"
        } else {
            "shell-disk-unlock-current-passphrase"
        }))
        .id(PASSPHRASE.into())
        .enabled(!state.busy)
        .on_submit(send(Message::Apply));
        if let Some(error) = &state.error {
            password = password.error(error.as_str());
        }
        let mut fields = column![password.into_element()];
        let new_secret = |secret: &'a Option<SecretText>,
                          label,
                          id: &'static str,
                          message: fn(SecretText) -> Message| {
            enz_secure_field(
                secret.as_ref().map_or("", SecretText::expose_secret),
                move |text| send(message(SecretText::new(text))),
                state.reveal,
                send(Message::Reveal),
            )
            .label(tr(label))
            .id(id.into())
            .enabled(!state.busy)
            .on_submit(send(Message::Apply))
        };
        if chosen == Mode::Pin {
            let pin = new_secret(
                &state.pin,
                "shell-disk-unlock-new-pin",
                "disk-unlock-new-pin",
                Message::Pin,
            );
            fields = fields.push(pin.into_element());
        }
        if chosen == Mode::NewPassphrase {
            let new = new_secret(
                &state.pin,
                "shell-disk-unlock-new-passphrase",
                "disk-unlock-new-passphrase",
                Message::Pin,
            );
            let mut again = new_secret(
                &state.again,
                "shell-disk-unlock-new-passphrase-again",
                "disk-unlock-new-passphrase-again",
                Message::Again,
            );
            if state.mistyped() {
                again = again.error(tr("shell-disk-unlock-new-passphrase-differs"));
            }
            fields = fields.push(new.into_element()).push(again.into_element());
        }
        if state.busy {
            fields = fields.push(
                enz_text(tr("shell-disk-unlock-applying"))
                    .size(TextSize::Footnote)
                    .tone(TextTone::Muted),
            );
        }
        RowForm::new(row, fields)
            .lead(tr(detail))
            .buttons(
                enz_button(tr("shell-cancel"), send(Message::Cancel))
                    .id("disk-unlock-cancel".into())
                    .enabled(!state.busy),
                enz_button(tr(confirm), send(Message::Apply))
                    .id("disk-unlock-apply".into())
                    .enabled(state.ready()),
            )
            .view(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_encrypted_disk_keeps_its_page_without_automatic_unlock() {
        let applies = |status| {
            DiskUnlock {
                status: Some(status),
                ..DiskUnlock::default()
            }
            .applies()
        };
        assert!(applies(
            json!({"available": false, "encrypted": true, "reason": "no-tpm"})
        ));
        assert!(!applies(json!({"available": false, "encrypted": false})));
    }
}
