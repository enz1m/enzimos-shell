//! Fingerprint unlock for a locked session.
//!
//! The password remains required while saved credentials are locked, unless it has already failed
//! to unlock them.

use crate::auth;
use enzimos_shell::fingerprint::{self as policy, PasswordPolicy};
use enzimos_shell::i18n::tr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const QUERY_LIMIT: Duration = Duration::from_secs(2);
const FIRST_RETRY: Duration = Duration::from_secs(2);
const LAST_RETRY: Duration = Duration::from_secs(60);
// A hot reader prompts and fails at once, so only a longer attempt resets the backoff.
const STEADY_ATTEMPT: Duration = Duration::from_secs(30);
// Suspend time counts in the boot clock but not in the monotonic clock.
const SLEEP_GAP: Duration = Duration::from_secs(1);
// A reader may need a moment to return after waking; failures in that time stay silent.
const WAKE_GRACE: Duration = Duration::from_secs(10);
const WAKE_RETRY: Duration = Duration::from_millis(500);

/// What the fingerprint thread reports to the lock.
pub(crate) enum Report {
    /// The reader waits for a finger.
    Ready,
    /// The reader asks for another scan, saying why.
    Retry(String),
    /// The reader stopped answering for now; the text explains while it is new.
    Paused(Option<String>),
    /// No reader or enrollment: fingerprint unlock is not offered.
    Gone,
    /// Fingerprint unlock waits for the password first.
    NeedsPassword(String),
    /// The enrolled finger matched.
    Matched,
    /// A finger was read but not recognized; more attempts remain.
    Mismatch,
    /// The reader exhausted its allowed attempts.
    LockedOut,
}

/// What a pam_fprintd message says, read from its untranslated text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scan {
    /// The reader is waiting for a finger.
    Prompt,
    Retry,
    NoMatch,
    TimedOut,
}

// pam_fprintd translates with the calling process's locale, which neither the
// lock nor greetd sets, so its C-locale messages are mapped to localized text.
pub(crate) fn guidance(message: &str) -> (Scan, String) {
    let swipe = message.contains("wip");
    let retry = |retry: policy::Retry| (Scan::Retry, retry.hint(swipe).to_owned());
    match message {
        "Failed to match fingerprint" => (Scan::NoMatch, tr("shell-fingerprint-try-again").into()),
        "Verification timed out" => (
            Scan::TimedOut,
            tr("shell-fingerprint-timed-out-sign-in").into(),
        ),
        "Place your finger on the reader again" | "Swipe your finger again" => {
            retry(policy::Retry::Unclear)
        }
        "Swipe was too short, try again" => retry(policy::Retry::TooShort),
        "Swipe was too fast, try again" | "Finger scan was too fast, try again" => {
            retry(policy::Retry::TooFast)
        }
        m if m.starts_with("Your finger was not centered") => retry(policy::Retry::NotCentered),
        m if m.starts_with("Remove your finger") => retry(policy::Retry::Lift),
        _ => (
            Scan::Prompt,
            tr(if swipe {
                "shell-fingerprint-lock-swipe"
            } else {
                "shell-fingerprint-lock-touch"
            })
            .into(),
        ),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Keyring {
    Locked,
    /// Unlocked, absent, not running, or not answering.
    Open,
}

#[derive(Debug, PartialEq, Eq)]
enum Next {
    Retry(Duration),
    Stop,
}

/// Whether the lock waits for the password rather than a finger.
fn password_first(keyring: Keyring, password_tried: bool) -> bool {
    keyring == Keyring::Locked && !password_tried
}

fn after_unavailable(prompted: bool, waking: bool, failures: u32) -> Next {
    if waking {
        Next::Retry(WAKE_RETRY)
    } else if prompted {
        Next::Retry(
            FIRST_RETRY
                .saturating_mul(1 << failures.min(8))
                .min(LAST_RETRY),
        )
    } else {
        Next::Stop
    }
}

fn runtime_file(name: &str) -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    runtime.is_absolute().then(|| runtime.join(name))
}

fn marker() -> Option<PathBuf> {
    runtime_file("enzui-lock-keyring-password-tried")
}

/// Records that a password unlock happened while the lock was waiting for it.
pub(crate) fn password_used_for_keyring() {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(path) = marker() {
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path);
    }
}

/// Whether the lock waits for the password because saved credentials are locked.
pub(crate) fn credentials_need_password() -> bool {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return false;
    };
    let password_tried = marker().is_some_and(|path| path.exists());
    password_first(runtime.block_on(keyring()), password_tried)
}

pub(crate) fn sleep_gap() -> Duration {
    use rustix::time::{ClockId, clock_gettime};
    let span = |id| {
        let t = clock_gettime(id);
        Duration::new(
            t.tv_sec.max(0) as u64,
            t.tv_nsec.clamp(0, 999_999_999) as u32,
        )
    };
    span(ClockId::Boottime).saturating_sub(span(ClockId::Monotonic))
}

async fn keyring() -> Keyring {
    let query = async {
        let bus = zbus::Connection::session().await.ok()?;
        let dbus = zbus::fdo::DBusProxy::new(&bus).await.ok()?;
        let name = zbus::names::BusName::try_from("org.freedesktop.secrets").ok()?;
        // Asking a stopped keyring would start it locked; the password could not reach it.
        if !dbus.name_has_owner(name).await.ok()? {
            return None;
        }
        let service = zbus::Proxy::new(
            &bus,
            "org.freedesktop.secrets",
            "/org/freedesktop/secrets",
            "org.freedesktop.Secret.Service",
        )
        .await
        .ok()?;
        let path: zbus::zvariant::OwnedObjectPath =
            service.call("ReadAlias", &("default",)).await.ok()?;
        if path.as_str() == "/" {
            return None;
        }
        let collection = zbus::Proxy::new(
            &bus,
            "org.freedesktop.secrets",
            path,
            "org.freedesktop.Secret.Collection",
        )
        .await
        .ok()?;
        collection.get_property::<bool>("Locked").await.ok()
    };
    match tokio::time::timeout(QUERY_LIMIT, query).await {
        Ok(Some(true)) => Keyring::Locked,
        _ => Keyring::Open,
    }
}

async fn preparing_for_sleep() -> bool {
    let query = async {
        let bus = zbus::Connection::system().await.ok()?;
        let manager = zbus::Proxy::new(
            &bus,
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        )
        .await
        .ok()?;
        manager.get_property::<bool>("PreparingForSleep").await.ok()
    };
    matches!(
        tokio::time::timeout(QUERY_LIMIT, query).await,
        Ok(Some(true))
    )
}

struct Wake {
    gap: Duration,
    last: Option<Instant>,
}

impl Wake {
    /// Waits out a sleep in progress, then says whether the system woke only moments ago.
    fn settle(&mut self, runtime: &tokio::runtime::Runtime) -> bool {
        let mut slept = false;
        while runtime.block_on(preparing_for_sleep()) {
            slept = true;
            std::thread::sleep(Duration::from_millis(200));
        }
        let gap = sleep_gap();
        if slept || gap > self.gap + SLEEP_GAP {
            self.last = Some(Instant::now());
        }
        self.gap = gap;
        self.last.is_some_and(|last| last.elapsed() < WAKE_GRACE)
    }

    /// Waits before the next attempt: until `delay` passes, the system wakes or a dark screen
    /// lights up. A failing reader is left alone while every screen is off.
    fn pause(&mut self, delay: Duration) {
        let end = Instant::now() + delay;
        let mut dark = false;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            std::thread::sleep(if dark {
                WAKE_RETRY
            } else {
                left.min(WAKE_RETRY)
            });
            if sleep_gap() > self.gap + SLEEP_GAP {
                return;
            }
            if screens_dark() {
                dark = true;
            } else if dark {
                self.last = Some(Instant::now());
                return;
            } else if Instant::now() >= end {
                return;
            }
        }
    }
}

fn screens_dark() -> bool {
    crate::hyprland_request(b"j/monitors")
        .and_then(|reply| serde_json::from_slice::<Vec<serde_json::Value>>(&reply).ok())
        .is_some_and(|screens| screens.iter().all(|screen| screen["dpmsStatus"] == false))
}

/// Offers fingerprint unlock until a finger matches, the reader refuses
/// further attempts, or no reader or enrolled finger exists. Blocking.
///
/// Sets `waiting_for_password` when the lock asks for the password to unlock
/// saved credentials instead.
pub(crate) fn run(report: &dyn Fn(Report), waiting_for_password: &AtomicBool) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    let mut wake = Wake {
        gap: sleep_gap(),
        last: None,
    };
    wake.settle(&runtime);
    while !runtime.block_on(enzimos_shell::fingerprint::has_enrolled()) {
        if !wake.settle(&runtime) {
            return;
        }
        wake.pause(WAKE_RETRY);
    }
    let password_tried = marker().is_some_and(|path| path.exists());
    let keyring = runtime.block_on(keyring());
    if keyring == Keyring::Open
        && let Some(path) = marker()
    {
        let _ = std::fs::remove_file(path);
    }
    if password_first(keyring, password_tried) {
        waiting_for_password.store(true, Ordering::Release);
        report(Report::NeedsPassword(
            tr("shell-fingerprint-credentials-locked").to_owned(),
        ));
        return;
    }
    let mut prompted = false;
    let mut failures = 0;
    loop {
        wake.settle(&runtime);
        match policy::password_policy() {
            PasswordPolicy::Ready => {}
            PasswordPolicy::LockedOut => return report(Report::LockedOut),
            PasswordPolicy::NeedsPassword => {
                return report(Report::NeedsPassword(
                    tr("shell-fingerprint-password-required").to_owned(),
                ));
            }
        }
        let started = Instant::now();
        let reached = AtomicBool::new(false);
        let show = |text: String| {
            reached.store(true, Ordering::Relaxed);
            match guidance(&text) {
                (Scan::Retry, text) => report(Report::Retry(text)),
                (Scan::NoMatch, _) => {}
                (Scan::Prompt | Scan::TimedOut, _) => report(Report::Ready),
            }
        };
        match auth::fingerprint(&show) {
            auth::Fingerprint::Matched if policy::password_policy() == PasswordPolicy::Ready => {
                return report(Report::Matched);
            }
            auth::Fingerprint::Matched => continue,
            auth::Fingerprint::Refused => {
                match policy::record_mismatch() {
                    PasswordPolicy::Ready => {}
                    PasswordPolicy::LockedOut => return report(Report::LockedOut),
                    PasswordPolicy::NeedsPassword => {
                        return report(Report::NeedsPassword(
                            tr("shell-fingerprint-password-required").to_owned(),
                        ));
                    }
                }
                report(Report::Mismatch);
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            auth::Fingerprint::Unavailable => {}
        }
        prompted |= reached.load(Ordering::Relaxed);
        let steady = started.elapsed() >= STEADY_ATTEMPT;
        let waking = wake.settle(&runtime);
        if steady || waking {
            failures = 0;
        }
        match after_unavailable(prompted || wake.last.is_some(), waking, failures) {
            Next::Stop => return report(Report::Gone),
            Next::Retry(delay) => {
                if !waking {
                    // A single failure is retried before the lock calls the reader unavailable.
                    report(Report::Paused(
                        (failures > 0).then(|| tr("shell-fingerprint-paused").to_owned()),
                    ));
                    failures += u32::from(!steady);
                }
                if steady {
                    std::thread::sleep(delay);
                } else {
                    wake.pause(delay);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_is_required_for_a_locked_keyring() {
        assert!(password_first(Keyring::Locked, false));
        assert!(!password_first(Keyring::Locked, true));
        assert!(!password_first(Keyring::Open, false));
    }

    #[test]
    fn interrupted_attempts_restart_but_a_missing_reader_does_not() {
        assert_eq!(after_unavailable(false, false, 0), Next::Stop);
        assert_eq!(after_unavailable(false, true, 0), Next::Retry(WAKE_RETRY));
        assert_eq!(after_unavailable(true, false, 0), Next::Retry(FIRST_RETRY));
        assert_eq!(after_unavailable(true, false, 40), Next::Retry(LAST_RETRY));
    }
}
