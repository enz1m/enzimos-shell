//! Fingerprint unlock for a locked session.
//!
//! The password remains required while saved credentials are locked, unless it has already failed
//! to unlock them.

use crate::auth;
use enzui_shell::i18n::tr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const QUERY_LIMIT: Duration = Duration::from_secs(2);
const PASSWORD_AGE: Duration = Duration::from_secs(48 * 60 * 60);
const MAX_MISMATCHES: u32 = 3;
const FIRST_RETRY: Duration = Duration::from_secs(2);
const LAST_RETRY: Duration = Duration::from_secs(60);
// A hot reader prompts and fails at once, so only a longer attempt resets the backoff.
const STEADY_ATTEMPT: Duration = Duration::from_secs(30);
// Suspend time counts in the boot clock but not in the monotonic clock.
const SLEEP_GAP: Duration = Duration::from_secs(1);

/// What the fingerprint thread reports to the lock.
pub(crate) enum Report {
    /// Text below the password field; `None` clears it.
    Text(Option<String>),
    /// The enrolled finger matched.
    Matched,
    /// The reader exhausted its allowed attempts.
    LockedOut,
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

fn after_unavailable(prompted: bool, slept: bool, failures: u32) -> Next {
    if slept {
        Next::Retry(Duration::ZERO)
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

fn boot_time() -> Duration {
    let time = rustix::time::clock_gettime(rustix::time::ClockId::Boottime);
    Duration::from_secs(time.tv_sec.max(0) as u64)
}

fn receipt() -> Option<PathBuf> {
    runtime_file("enzui-lock-password-confirmed")
}

fn still_fresh(now: Duration, saved: Duration) -> bool {
    now.checked_sub(saved).is_some_and(|age| age < PASSWORD_AGE)
}

fn password_recent() -> bool {
    receipt()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|stamp| stamp.parse::<u64>().ok())
        .is_some_and(|stamp| still_fresh(boot_time(), Duration::from_secs(stamp)))
}

pub(crate) fn password_confirmed() {
    if let Some(path) = receipt() {
        let _ = enzui_core::atomic_state::save_atomic_raw(
            &path,
            boot_time().as_secs().to_string().as_bytes(),
        );
    }
}

pub(crate) fn lock_out() {
    if let Some(path) = receipt() {
        let _ = std::fs::remove_file(path);
    }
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

fn sleep_gap() -> Duration {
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

fn wait_for_resume(runtime: &tokio::runtime::Runtime) {
    while runtime.block_on(preparing_for_sleep()) {
        std::thread::sleep(Duration::from_millis(500));
    }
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
    wait_for_resume(&runtime);
    if !runtime.block_on(enzui_shell::fingerprint::has_enrolled()) {
        return;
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
        report(Report::Text(Some(
            tr("shell-fingerprint-credentials-locked").to_owned(),
        )));
        return;
    }
    let mut prompted = false;
    let mut failures = 0;
    let mut mismatches = 0;
    loop {
        wait_for_resume(&runtime);
        if !password_recent() {
            return report(Report::Text(Some(
                tr("shell-fingerprint-password-required").to_owned(),
            )));
        }
        let gap = sleep_gap();
        let started = Instant::now();
        let reached = AtomicBool::new(false);
        let show = |text: String| {
            reached.store(true, Ordering::Relaxed);
            report(Report::Text(Some(text)));
        };
        match auth::fingerprint(&show) {
            auth::Fingerprint::Matched if password_recent() => return report(Report::Matched),
            auth::Fingerprint::Matched => continue,
            auth::Fingerprint::Refused => {
                mismatches += 1;
                if mismatches == MAX_MISMATCHES {
                    return report(Report::LockedOut);
                }
                report(Report::Text(Some(tr("shell-fingerprint-try-again").into())));
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            auth::Fingerprint::Unavailable => {}
        }
        prompted |= reached.load(Ordering::Relaxed);
        if started.elapsed() >= STEADY_ATTEMPT {
            failures = 0;
        }
        let slept = sleep_gap() > gap + SLEEP_GAP || runtime.block_on(preparing_for_sleep());
        match after_unavailable(prompted, slept, failures) {
            Next::Stop => return report(Report::Text(None)),
            Next::Retry(delay) => {
                if !delay.is_zero() {
                    report(Report::Text(
                        (started.elapsed() < STEADY_ATTEMPT)
                            .then(|| tr("shell-fingerprint-paused").to_owned()),
                    ));
                    failures += 1;
                    std::thread::sleep(delay);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_is_required_for_a_locked_keyring_or_an_expired_receipt() {
        assert!(password_first(Keyring::Locked, false));
        assert!(!password_first(Keyring::Locked, true));
        assert!(!password_first(Keyring::Open, false));
        let saved = Duration::from_secs(10);
        assert!(still_fresh(
            saved + PASSWORD_AGE - Duration::from_secs(1),
            saved
        ));
        assert!(!still_fresh(saved + PASSWORD_AGE, saved));
        assert!(!still_fresh(Duration::ZERO, saved));
    }

    #[test]
    fn interrupted_attempts_restart_but_a_missing_reader_does_not() {
        assert_eq!(after_unavailable(false, false, 0), Next::Stop);
        assert_eq!(
            after_unavailable(false, true, 0),
            Next::Retry(Duration::ZERO)
        );
        assert_eq!(after_unavailable(true, false, 0), Next::Retry(FIRST_RETRY));
        assert_eq!(after_unavailable(true, false, 40), Next::Retry(LAST_RETRY));
    }
}
