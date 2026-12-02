//! Queues optional disk unlock enrollment from Welcome.
//!
//! The helper waits for recovery preparation independently and notifies the user when enrollment
//! finishes.

use enzui_core::form::SecretText;
use enzui_shell::{
    i18n::tr,
    session_activity::{self, State},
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

#[cfg(test)]
#[path = "test_bus.rs"]
mod test_bus;

/// The argument that runs the background enrollment helper.
pub(crate) const ENROLL_ARGUMENT: &str = "--enroll-disk-unlock";
/// The longest the helper waits for recovery to be prepared.
const RECOVERY_WAIT: Duration = Duration::from_secs(3 * 60 * 60);
const RECOVERY_POLL: Duration = Duration::from_secs(10);
const RETRY_DELAY: Duration = Duration::from_secs(15);
const UNAVAILABLE_RETRIES: u32 = 20;
/// How long a failure notification can still open Settings.
const SETTINGS_OFFER: Duration = Duration::from_secs(60 * 60);
const SETTINGS_PAGE: &str = "privacy-security/disk-unlock";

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

/// The key of a notification's button; `default` is a click on the notification.
const BUTTON: &str = "continue";
const NOTIFICATIONS_SERVICE: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";

/// A notification the helper posted, with its signals in the order they were sent.
struct Posted {
    signals: zbus::MessageStream,
    id: u32,
}

/// Shows a notification, with a button labelled `action` when it is set.
/// The helper withdraws actionable notifications when their wait expires.
async fn notify(summary: &str, body: &str, action: Option<&str>) -> Option<Posted> {
    let connection = zbus::Connection::session().await.ok()?;
    // Subscribed before posting, through one stream so a click's ActionInvoked
    // is read before the NotificationClosed that follows it.
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(NOTIFICATIONS_SERVICE)
        .ok()?
        .build();
    let signals = zbus::MessageStream::for_match_rule(rule, &connection, None)
        .await
        .ok()?;
    let mut hints = std::collections::HashMap::<&str, zbus::zvariant::Value<'_>>::new();
    hints.insert(
        "desktop-entry",
        zbus::zvariant::Value::from(enzui_shell::welcome::APP_ID),
    );
    hints.insert("category", zbus::zvariant::Value::from("device"));
    let actions = action.map_or_else(Vec::new, |label| vec!["default", label, BUTTON, label]);
    let reply = connection
        .call_method(
            Some(NOTIFICATIONS_SERVICE),
            NOTIFICATIONS_PATH,
            Some(NOTIFICATIONS_SERVICE),
            "Notify",
            &(
                tr("welcome-window-title"),
                0u32,
                "lock",
                summary,
                body,
                actions,
                hints,
                if action.is_some() { 0i32 } else { -1i32 },
            ),
        )
        .await
        .ok()?;
    let id: u32 = reply.body().deserialize().ok()?;
    Some(Posted { signals, id })
}

/// Whether the user activated the notification before closing it or `limit` passed.
async fn activated(posted: Posted, limit: Duration) -> bool {
    use iced::futures::StreamExt as _;
    let Posted { mut signals, id } = posted;
    let wait = async {
        while let Some(Ok(message)) = signals.next().await {
            let header = message.header();
            match header.member().map(zbus::names::MemberName::as_str) {
                Some("ActionInvoked") => {
                    if let Ok((signal, key)) = message.body().deserialize::<(u32, String)>()
                        && signal == id
                    {
                        return key == "default" || key == BUTTON;
                    }
                }
                Some("NotificationClosed") => {
                    if let Ok((signal, _)) = message.body().deserialize::<(u32, u32)>()
                        && signal == id
                    {
                        return false;
                    }
                }
                _ => {}
            }
        }
        false
    };
    if let Ok(activated) = tokio::time::timeout(limit, wait).await {
        return activated;
    }
    let connection = zbus::Connection::from(&signals);
    let close = connection.call_method(
        Some(NOTIFICATIONS_SERVICE),
        NOTIFICATIONS_PATH,
        Some(NOTIFICATIONS_SERVICE),
        "CloseNotification",
        &id,
    );
    let _ = tokio::time::timeout(Duration::from_secs(2), close).await;
    false
}

/// Bounded retries for a backend that cannot be reached.
#[derive(Default)]
struct Retries {
    unavailable: u32,
}

/// What the helper does after the backend refuses an attempt.
#[derive(Debug, PartialEq, Eq)]
enum Next {
    /// Try again once the system or session settles.
    Retry,
    /// The authorization prompt went unanswered: ask the user to continue.
    Ask,
    /// Report the refusal.
    Stop,
}

/// Retries interruptions from the operation lock or session state. Legacy backends can report an
/// expired prompt as unknown, so confirm the unlock mode before retrying.
fn after_refusal(error: &Refusal, session: State, retries: &mut Retries) -> Next {
    match error {
        Refusal::Code(code) if code == "service-busy" => Next::Retry,
        Refusal::Code(code)
            if matches!(code.as_str(), "not-authorized" | "caller-session-changed")
                && matches!(session, State::Locked | State::Inactive) =>
        {
            Next::Retry
        }
        Refusal::Code(code) if code == "authorization-expired" || unknown(error) => Next::Ask,
        Refusal::Unavailable if retries.unavailable < UNAVAILABLE_RETRIES => {
            retries.unavailable += 1;
            Next::Retry
        }
        _ => Next::Stop,
    }
}

fn unknown(error: &Refusal) -> bool {
    matches!(error, Refusal::Code(code) if code == "internal-result-unknown-do-not-retry-automatically")
}

/// The disk unlock mode the backend reports, when it can be read.
async fn current_mode() -> Option<String> {
    let backend = Backend::connect().await?;
    let status = backend.query("disk-unlock").await.ok()?;
    status["mode"].as_str().map(str::to_owned)
}

/// Waits while recovery is prepared or the session is locked; false at the deadline.
async fn settle(deadline: tokio::time::Instant) -> bool {
    let mut reported = None;
    loop {
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        let waiting = if recovery_preparing().await {
            Some("recovery to be prepared")
        } else if matches!(
            session_activity::current().await,
            State::Locked | State::Inactive
        ) {
            Some("the session to be unlocked")
        } else {
            None
        };
        let Some(waiting) = waiting else {
            return true;
        };
        if reported != Some(waiting) {
            eprintln!("enzui-welcome: disk unlock waits for {waiting}");
            reported = Some(waiting);
        }
        tokio::time::sleep(RECOVERY_POLL).await;
    }
}

/// Why the helper ended without enrolling.
enum Outcome {
    Refused(Refusal),
    /// The user closed the request to continue.
    Declined,
}

async fn enroll(mode: &str, password: SecretText, pin: Option<SecretText>) -> Result<(), Outcome> {
    let deadline = tokio::time::Instant::now() + RECOVERY_WAIT;
    let mut retries = Retries::default();
    let mut last = Refusal::Unavailable;
    while settle(deadline).await {
        let attempt = match Backend::connect().await {
            Some(backend) => backend.set_disk_unlock(mode, &password, pin.as_ref()).await,
            None => Err(Refusal::Unavailable),
        };
        let error = match attempt {
            Ok(status) if status["available"] == true && status["mode"] == mode => return Ok(()),
            Ok(_) => return Err(Outcome::Refused(Refusal::Uncertain)),
            Err(error) => error,
        };
        eprintln!("enzui-welcome: disk unlock refused: {error:?}");
        let session = session_activity::current().await;
        match after_refusal(&error, session, &mut retries) {
            Next::Retry => tokio::time::sleep(RETRY_DELAY).await,
            Next::Ask => {
                match current_mode().await.as_deref() {
                    Some(current) if current == mode => return Ok(()),
                    Some("passphrase") => {}
                    _ if unknown(&error) => return Err(Outcome::Refused(error)),
                    _ => {}
                }
                let posted = notify(
                    tr("welcome-tpm-continue-title"),
                    tr("welcome-tpm-continue"),
                    Some(tr("shell-continue")),
                )
                .await;
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                let Some(posted) = posted else {
                    return Err(Outcome::Refused(error));
                };
                if !activated(posted, remaining).await {
                    return Err(Outcome::Declined);
                }
            }
            Next::Stop => return Err(Outcome::Refused(error)),
        }
        last = error;
    }
    Err(Outcome::Refused(last))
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
                eprintln!("enzui-welcome: disk unlock set to {mode}");
                notify(tr("welcome-tpm-done-title"), tr("welcome-tpm-done"), None).await;
                std::process::ExitCode::SUCCESS
            }
            Err(Outcome::Declined) => {
                eprintln!("enzui-welcome: disk unlock setup closed by the user");
                std::process::ExitCode::FAILURE
            }
            Err(Outcome::Refused(error)) => {
                eprintln!("enzui-welcome: disk unlock not set up: {error:?}");
                let body = format!("{} {}", error.message(), tr("welcome-tpm-settings"));
                if let Some(posted) = notify(
                    tr("welcome-tpm-failed-title"),
                    &body,
                    Some(tr("shell-open-settings")),
                )
                .await
                    && activated(posted, SETTINGS_OFFER).await
                {
                    let _ = std::process::Command::new(enzui_shell::welcome::settings_program())
                        .env("ENZUI_SETTINGS_PAGE", SETTINGS_PAGE)
                        .stdin(std::process::Stdio::null())
                        .spawn();
                }
                std::process::ExitCode::FAILURE
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    };

    #[tokio::test]
    async fn a_timed_out_setup_offer_is_withdrawn() {
        struct Notifications(Arc<AtomicU32>);

        #[zbus::interface(name = "org.freedesktop.Notifications")]
        impl Notifications {
            fn close_notification(&self, id: u32) {
                if self.0.load(Ordering::Relaxed) == id {
                    self.0.store(0, Ordering::Relaxed);
                }
            }
        }

        let bus = test_bus::Bus::start();
        let id = 1;
        let active = Arc::new(AtomicU32::new(id));
        let _server = bus
            .serve(
                "org.freedesktop.Notifications",
                "/org/freedesktop/Notifications",
                Notifications(Arc::clone(&active)),
            )
            .await;
        let client = bus.client().await;
        let posted = Posted {
            signals: zbus::MessageStream::from(&client),
            id,
        };
        assert!(!activated(posted, Duration::ZERO).await);
        assert_eq!(active.load(Ordering::Relaxed), 0);
    }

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

    #[test]
    fn helper_retries_only_refusals_that_can_clear() {
        let code = |code: &str| Refusal::Code(code.into());
        let mut retries = Retries::default();
        let mut next = |error: &Refusal, session| after_refusal(error, session, &mut retries);
        assert_eq!(next(&code("service-busy"), State::Active), Next::Retry);
        assert_eq!(next(&code("not-authorized"), State::Locked), Next::Retry);
        assert_eq!(
            next(&code("not-authorized"), State::Active),
            Next::Stop,
            "a cancelled authorization is final"
        );
        assert_eq!(next(&code("disk-tpm-key-unsupported"), State::Active), Next::Stop);
        assert_eq!(next(&code("authorization-expired"), State::Active), Next::Ask);
        assert_eq!(
            next(&code("internal-result-unknown-do-not-retry-automatically"), State::Active),
            Next::Ask
        );
        for _ in 0..UNAVAILABLE_RETRIES {
            assert_eq!(next(&Refusal::Unavailable, State::Active), Next::Retry);
        }
        assert_eq!(next(&Refusal::Unavailable, State::Active), Next::Stop);
    }
}
