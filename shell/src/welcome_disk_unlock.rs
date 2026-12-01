//! Welcome's optional disk unlock step and the background enrollment it starts.
//!
//! Welcome only collects the passphrase. Enrollment waits for the first recovery
//! image, which can take many minutes, so a helper process finishes it after
//! Welcome closes and reports the outcome as a notification.

use enzui_core::form::SecretText;
use enzui_shell::{
    i18n::tr,
    system_settings::enzimos::{Backend, Refusal},
};
use enzui_widgets::{
    checkbox::enz_checkbox,
    preferences_row::enz_preferences_row,
    secure_field::enz_secure_field,
    text::{TextTone, enz_text},
};
use iced::{
    Element, Length, Task,
    widget::{column, container},
};
use std::io::{Read as _, Write as _};
use std::time::Duration;

/// The argument that runs the background enrollment helper.
pub(crate) const ENROLL_ARGUMENT: &str = "--enroll-disk-unlock";
/// The longest the helper waits for recovery to be prepared.
const RECOVERY_WAIT: Duration = Duration::from_secs(3 * 60 * 60);
const RECOVERY_POLL: Duration = Duration::from_secs(10);

pub(super) struct Setup {
    enabled: bool,
    password: Option<SecretText>,
    pin: Option<SecretText>,
    confirmation: Option<SecretText>,
    use_pin: bool,
    reveal: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum Message {
    Available(bool),
    Enabled(bool),
    Password(SecretText),
    UsePin(bool),
    Pin(SecretText),
    ConfirmPin(SecretText),
    Reveal,
}

/// Whether this boot can enroll the TPM and still unlocks with the passphrase.
pub(super) fn query() -> Task<Message> {
    Task::perform(
        async {
            for attempt in 0..5 {
                if let Some(backend) = Backend::connect().await
                    && let Ok(status) = backend.query("disk-unlock").await
                {
                    return status["available"] == true && status["mode"] == "passphrase";
                }
                if attempt < 4 {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
            false
        },
        Message::Available,
    )
}

/// The secret and mode handed to the helper when Welcome finishes.
pub(super) struct Enrollment {
    mode: &'static str,
    /// The passphrase, then a NUL and the PIN in PIN mode.
    secret: SecretText,
}

impl Setup {
    pub(super) fn new() -> Self {
        Self {
            enabled: true,
            password: None,
            pin: None,
            confirmation: None,
            use_pin: false,
            reveal: false,
        }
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

    /// Whether Finish may proceed: the step is off, or its input is complete.
    pub(super) fn ready(&self) -> bool {
        !self.enabled || self.valid()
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

    /// Takes the entered secret for the helper, clearing the form.
    pub(super) fn take(&mut self) -> Option<Enrollment> {
        if !self.enabled || !self.valid() {
            return None;
        }
        let password = self.password.take()?;
        let pin = self.pin.take();
        self.confirmation = None;
        let mut secret = String::with_capacity(1024 + 17);
        secret.push_str(password.expose_secret());
        if self.use_pin {
            secret.push('\0');
            secret.push_str(pin?.expose_secret());
        }
        Some(Enrollment {
            mode: if self.use_pin { "pin" } else { "tpm" },
            secret: SecretText::new(secret),
        })
    }

    pub(super) fn update(&mut self, event: Message) {
        match event {
            Message::Enabled(enabled) => {
                self.enabled = enabled;
                if !enabled {
                    self.password = None;
                    self.pin = None;
                    self.confirmation = None;
                }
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
            Message::Available(_) => {}
        }
    }

    pub(super) fn view(&self, live: bool) -> Element<'_, Message> {
        let switch = enz_preferences_row(tr("welcome-tpm-enable"))
            .subtitle(tr("welcome-tpm-enable-description"))
            .icon("lock")
            .switch(self.enabled, Message::Enabled)
            .enabled(live)
            .id_prefix("welcome-tpm")
            .into_element();
        let mut page = column![switch].spacing(16);
        if !self.enabled {
            return page.into();
        }
        let mut fields = column![
            enz_secure_field(
                self.password(),
                |text| Message::Password(SecretText::new(text)),
                self.reveal,
                Message::Reveal,
            )
            .label(tr("shell-disk-unlock-passphrase"))
            .id_prefix("welcome-tpm-passphrase")
            .enabled(live)
            .into_element(),
            enz_checkbox(self.use_pin, tr("welcome-tpm-use-pin"), Message::UsePin).into_element(),
        ]
        .spacing(12);
        if self.use_pin {
            fields = fields
                .push(
                    enz_secure_field(
                        self.pin(),
                        |text| Message::Pin(SecretText::new(text)),
                        self.reveal,
                        Message::Reveal,
                    )
                    .label(tr("shell-disk-unlock-new-pin"))
                    .id_prefix("welcome-tpm-pin")
                    .enabled(live)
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
                    .id_prefix("welcome-tpm-confirm")
                    .enabled(live)
                    .into_element(),
                );
        }
        page = page.push(container(fields).width(Length::Fill.max(enzui_theme::text_scale::ui_px(420.0))));
        page.push(
            enz_text(tr("welcome-tpm-background"))
                .tone(TextTone::Muted)
                .wrap(true)
                .into_element(),
        )
        .into()
    }
}

/// Starts the helper with the secret on its standard input. Its own scope keeps
/// it running when Welcome's unit stops; the fixed name admits one at a time.
pub(super) fn spawn(enrollment: &Enrollment) -> Result<(), String> {
    let program = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut child = std::process::Command::new("/usr/bin/systemd-run")
        .args([
            "--user",
            "--scope",
            "--quiet",
            "--collect",
            "--unit",
            "enzui-welcome-disk-unlock",
            "--",
        ])
        .arg(program)
        .args([ENROLL_ARGUMENT, enrollment.mode])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| tr("welcome-could-not-save").to_owned())?;
    stdin
        .write_all(enrollment.secret.expose_secret().as_bytes())
        .map_err(|error| error.to_string())?;
    drop(stdin);
    // A refused scope, such as one already running, exits at once.
    std::thread::sleep(Duration::from_millis(300));
    match child.try_wait() {
        Ok(Some(status)) if !status.success() => Err(tr("welcome-tpm-not-started").to_owned()),
        _ => Ok(()),
    }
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
    tokio::time::timeout(Duration::from_secs(5), recovery_jobs())
        .await
        .is_ok_and(|result| result.unwrap_or(false))
}

async fn notify(summary: &str, body: &str) {
    let Ok(connection) = zbus::Connection::session().await else {
        return;
    };
    let mut hints = std::collections::HashMap::<&str, zbus::zvariant::Value<'_>>::new();
    hints.insert(
        "desktop-entry",
        zbus::zvariant::Value::from(enzui_shell::welcome::APP_ID),
    );
    hints.insert("category", zbus::zvariant::Value::from("device"));
    let _ = connection
        .call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(
                tr("welcome-window-title"),
                0u32,
                "lock",
                summary,
                body,
                Vec::<&str>::new(),
                hints,
                0i32,
            ),
        )
        .await;
}

async fn enroll(mode: &str, password: SecretText, pin: Option<SecretText>) -> Result<(), Refusal> {
    let deadline = tokio::time::Instant::now() + RECOVERY_WAIT;
    while recovery_preparing().await {
        if tokio::time::Instant::now() >= deadline {
            return Err(Refusal::Unavailable);
        }
        tokio::time::sleep(RECOVERY_POLL).await;
    }
    let backend = Backend::connect().await.ok_or(Refusal::Unavailable)?;
    let status = backend.set_disk_unlock(mode, &password, pin.as_ref()).await?;
    if status["available"] == true && status["mode"] == mode {
        Ok(())
    } else {
        Err(Refusal::Uncertain)
    }
}

/// Runs the helper: reads the passphrase (and PIN after a NUL) from standard
/// input, waits for recovery, enrolls, and notifies the outcome.
pub(crate) fn helper_main(mode: &str) -> std::process::ExitCode {
    if !matches!(mode, "tpm" | "pin") {
        return std::process::ExitCode::from(2);
    }
    let mut input = Vec::with_capacity(1024 + 18);
    let read = std::io::stdin().take(1024 + 17).read_to_end(&mut input);
    let Ok(input) = String::from_utf8(input).map(SecretText::new) else {
        return std::process::ExitCode::from(2);
    };
    if read.is_err() {
        return std::process::ExitCode::FAILURE;
    }
    let (password, pin) = match input.expose_secret().split_once('\0') {
        Some((password, pin)) => (password, Some(pin)),
        None => (input.expose_secret(), None),
    };
    if (mode == "pin") != pin.is_some() {
        return std::process::ExitCode::from(2);
    }
    let password = SecretText::new(password.to_owned());
    let pin = pin.map(|pin| SecretText::new(pin.to_owned()));
    drop(input);
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return std::process::ExitCode::FAILURE;
    };
    runtime.block_on(async {
        match enroll(mode, password, pin).await {
            Ok(()) => {
                notify(tr("welcome-tpm-done-title"), tr("welcome-tpm-done")).await;
                std::process::ExitCode::SUCCESS
            }
            Err(error) => {
                let body = format!("{} {}", error.message(), tr("welcome-tpm-settings"));
                notify(tr("welcome-tpm-failed-title"), &body).await;
                std::process::ExitCode::FAILURE
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finish_waits_for_complete_input_and_hands_over_one_secret() {
        let mut setup = Setup::new();
        assert!(!setup.ready(), "an enabled step needs a passphrase");
        setup.update(Message::Password(SecretText::new("disk words".into())));
        setup.update(Message::UsePin(true));
        setup.update(Message::Pin(SecretText::new("1234".into())));
        setup.update(Message::ConfirmPin(SecretText::new("1243".into())));
        assert!(!setup.ready(), "a mismatched PIN blocks Finish");
        setup.update(Message::ConfirmPin(SecretText::new("1234".into())));
        let enrollment = setup.take().expect("complete input enrolls");
        assert_eq!(enrollment.mode, "pin");
        assert_eq!(enrollment.secret.expose_secret(), "disk words\x001234");
        assert!(setup.take().is_none(), "the secret is handed over once");

        let mut skipped = Setup::new();
        skipped.update(Message::Enabled(false));
        assert!(skipped.ready() && skipped.take().is_none());
    }
}
