//! Face unlock for a locked session.
//!
//! An attempt starts when the prompt appears (a key, a click, a touch or waking the screen)
//! or when the face button is pressed, never on its own, so the camera is not used while
//! nobody is at the computer. The password field works throughout. Fingerprint and face share
//! the password receipt and the failure count.

use crate::auth;
use enzui_shell::fingerprint::{self as policy, PasswordPolicy};
use enzui_shell::i18n::tr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

/// Howdy stops after its own timeout; this bounds a camera or helper that hangs anyway.
const DEADLINE: Duration = Duration::from_secs(12);

/// What the face thread reports to the lock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Report {
    /// The camera is looking.
    Looking,
    Matched,
    /// No enrolled face was seen before the timeout; another try is possible.
    NotRecognized,
    /// The camera saw only darkness, usually a closed shutter. Not counted as a failure.
    Dark,
    /// Face unlock waits for the password first; the text says why.
    NeedsPassword(String),
    /// Too many failures: only the password unlocks now.
    LockedOut,
    /// Face unlock is not available in this session, with a reason worth showing.
    Gone(Option<String>),
}

/// What Howdy's messages say about a refused attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// Counted as a failure: a timeout, or any other refusal Howdy explains.
    TimedOut,
    Dark,
    /// No message: no face model, or the camera cannot be opened.
    Silent,
}

// Howdy translates its messages, so only the English dark notice is recognised; any other
// explained refusal counts as a failure rather than going unrecorded.
pub(crate) fn refusal(messages: &[String]) -> Refusal {
    if messages.iter().any(|m| m.contains("too dark")) {
        Refusal::Dark
    } else if messages.iter().any(|m| !m.trim().is_empty()) {
        Refusal::TimedOut
    } else {
        Refusal::Silent
    }
}

fn stop_for(policy: PasswordPolicy) -> Option<Report> {
    match policy {
        PasswordPolicy::Ready => None,
        PasswordPolicy::LockedOut => Some(Report::LockedOut),
        PasswordPolicy::NeedsPassword => Some(Report::NeedsPassword(
            tr("shell-face-password-required").to_owned(),
        )),
    }
}

enum Attempt {
    Done(auth::Face, Vec<String>),
    Stalled,
}

fn attempt() -> Attempt {
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let messages = std::cell::RefCell::new(Vec::new());
        let show = |text: String| messages.borrow_mut().push(text);
        let result = auth::face(&show);
        let _ = done.send((result, messages.into_inner()));
    });
    match finished.recv_timeout(DEADLINE) {
        Ok((result, messages)) => Attempt::Done(result, messages),
        Err(_) => Attempt::Stalled,
    }
}

/// Offers face unlock each time `triggers` fires or the computer wakes from sleep, until a
/// face matches or face unlock stops being available. Blocking.
///
/// Sets `waiting_for_password` when the lock asks for the password to unlock saved
/// credentials instead, as fingerprint unlock does.
pub(crate) fn run(
    report: &dyn Fn(Report),
    triggers: &mpsc::Receiver<()>,
    waiting_for_password: &AtomicBool,
) {
    if crate::fingerprint::credentials_need_password() {
        waiting_for_password.store(true, Ordering::Release);
        return report(Report::NeedsPassword(
            tr("shell-fingerprint-credentials-locked").to_owned(),
        ));
    }
    let mut gap = crate::fingerprint::sleep_gap();
    loop {
        match triggers.recv_timeout(Duration::from_secs(1)) {
            Ok(()) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
            // Waking from sleep counts as someone at the computer.
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let now = crate::fingerprint::sleep_gap();
                let woke = now > gap + Duration::from_secs(1);
                gap = now;
                if !woke {
                    continue;
                }
            }
        }
        // Several triggers in a row (a burst of keys) make one attempt.
        while triggers.try_recv().is_ok() {}
        if let Some(stop) = stop_for(policy::password_policy()) {
            return report(stop);
        }
        report(Report::Looking);
        let (result, messages) = match attempt() {
            Attempt::Done(result, messages) => (result, messages),
            Attempt::Stalled => {
                return report(Report::Gone(Some(tr("shell-face-not-responding").to_owned())));
            }
        };
        match result {
            auth::Face::Matched => match stop_for(policy::password_policy()) {
                None => return report(Report::Matched),
                Some(stop) => return report(stop),
            },
            auth::Face::Unavailable => return report(Report::Gone(None)),
            auth::Face::Refused => match refusal(&messages) {
                Refusal::Silent => return report(Report::Gone(None)),
                Refusal::Dark => report(Report::Dark),
                Refusal::TimedOut => match stop_for(policy::record_mismatch()) {
                    None => report(Report::NotRecognized),
                    Some(stop) => return report(stop),
                },
            },
        }
        // Keys pressed during the attempt do not start another one.
        while triggers.try_recv().is_ok() {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn howdy_messages_classify_a_refusal() {
        assert_eq!(
            refusal(&["Face verification timed out".into()]),
            Refusal::TimedOut
        );
        assert_eq!(
            refusal(&["Camera image is too dark for detection".into()]),
            Refusal::Dark
        );
        assert_eq!(
            refusal(&["Время проверки лица истекло".into()]),
            Refusal::TimedOut
        );
        assert_eq!(refusal(&["Unknown error: 3".into()]), Refusal::TimedOut);
        assert_eq!(refusal(&[]), Refusal::Silent);
    }

    #[test]
    fn the_password_policy_can_end_face_unlock() {
        assert_eq!(stop_for(PasswordPolicy::Ready), None);
        assert_eq!(stop_for(PasswordPolicy::LockedOut), Some(Report::LockedOut));
        assert!(matches!(
            stop_for(PasswordPolicy::NeedsPassword),
            Some(Report::NeedsPassword(_))
        ));
    }
}
