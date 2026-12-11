use super::*;
use enzui_shell::i18n;

/// Requests to greetd, its replies, and the socket that turns readable when a
/// reply arrives, so a login screen waiting for nothing sleeps.
pub(super) type GreeterLink = (
    mpsc::Sender<greetd::Request>,
    mpsc::Receiver<greetd::Event>,
    Option<std::os::unix::net::UnixStream>,
);

pub(super) fn start_greeter(ui: &mut ui::Ui) -> GreeterLink {
    let users = accounts::users();
    let (last_user, last_session) = accounts::last();
    let user = last_user
        .and_then(|n| users.iter().position(|u| u.name == n))
        .unwrap_or(0);
    let preview = std::env::var("ENZUI_SHELL_PLATFORM_PREVIEW").as_deref() == Ok("1");
    let primary_display = if !preview && let Some(account) = users.get(user) {
        let (language, display) = accounts::preferences(&account.name);
        i18n::select(language);
        display
    } else {
        None
    };
    let sessions = accounts::sessions();
    let session = last_session
        .and_then(|id| sessions.iter().position(|s| s.id == id))
        .unwrap_or(0);
    let (requests, receiver) = mpsc::channel();
    let (sender, replies) = mpsc::channel();
    std::thread::spawn(move || greetd::run(receiver, sender));
    let (events, wake) = ringing(replies);
    let empty = users.is_empty();
    ui.greeter = Some(ui::Greeter {
        users,
        user,
        primary_display,
        sessions,
        session,
        prompt: None,
        notice: None,
        fingerprint: false,
        fingerprint_waiting: false,
        scan: crate::fingerprint::Scan::Prompt,
        fingerprint_notice: false,
        face: false,
        face_waiting: false,
        power: !preview,
        existing: None,
    });
    if empty {
        ui.error = Some((
            tr("shell-no-user-account-can-sign-in-here").into(),
            Instant::now(),
        ));
    } else {
        begin(ui, &requests);
    }
    (requests, events, wake)
}

fn begin(ui: &mut ui::Ui, requests: &mpsc::Sender<greetd::Request>) {
    let Some(greeter) = ui.greeter.as_mut() else {
        return;
    };
    greeter.prompt = None;
    greeter.notice = None;
    greeter.existing = None;
    greeter.fingerprint = false;
    greeter.fingerprint_waiting = false;
    greeter.scan = crate::fingerprint::Scan::Prompt;
    greeter.fingerprint_notice = false;
    greeter.face = false;
    greeter.face_waiting = false;
    let Some(user) = greeter.users.get(greeter.user) else {
        return;
    };
    greeter.fingerprint = enzui_shell::fingerprint::startup_supported()
        && enzui_shell::fingerprint::startup_for(user.uid);
    greeter.face = enzui_shell::face_unlock::greeter_supported()
        && enzui_shell::face_unlock::greeter_ready(user.uid);
    // Already signed in on this seat (fast user switching): its own lock
    // screen asks for the password, so no second desktop is started.
    if switch::available()
        && let Some(id) = switch::existing_session(&user.name)
    {
        greeter.existing = Some(id);
        greeter.notice =
            Some(tr("shell-already-signed-in-its-lock-screen-asks-for-the-password").into());
        let _ = requests.send(greetd::Request::Cancel);
        return;
    }
    let _ = requests.send(greetd::Request::Begin(user.name.clone()));
}

// Howdy's untranslated messages during a face sign-in, as the greeter's own words.
fn face_notice(text: &str) -> &'static str {
    match crate::face::refusal(&[text.to_owned()]) {
        crate::face::Refusal::Dark => tr("shell-face-lock-dark"),
        _ => tr("shell-face-greeter-not-recognized"),
    }
}

// The scan ended without signing in: say why, and whether another attempt is possible.
fn fingerprint_outcome(allowed: bool, last: Option<crate::fingerprint::Scan>) -> &'static str {
    use crate::fingerprint::Scan;
    match (allowed, last) {
        (false, Some(Scan::NoMatch)) => "shell-fingerprint-not-recognized",
        (true, Some(Scan::NoMatch)) => "shell-fingerprint-greeter-try-again",
        (true, Some(Scan::TimedOut)) => "shell-fingerprint-timed-out-sign-in",
        _ => "shell-fingerprint-paused",
    }
}

pub(super) fn greeter_action(
    ui: &mut ui::Ui,
    action: ui::Message,
    requests: &mpsc::Sender<greetd::Request>,
) {
    if matches!(
        action,
        ui::Message::CancelFingerprint | ui::Message::Fingerprint | ui::Message::Face
    ) && ui.greeter.as_ref().is_some_and(ui::Greeter::biometric_waiting)
    {
        ui.phase = ui::Phase::Idle;
        begin(ui, requests);
        return;
    }
    if ui.phase != ui::Phase::Idle {
        return;
    }
    let Some(greeter) = ui.greeter.as_mut() else {
        return;
    };
    let users = greeter.users.len().max(1);
    match action {
        ui::Message::Fingerprint if greeter.offers_fingerprint() => {
            greeter.fingerprint_waiting = true;
            greeter.notice = None;
            greeter.scan = crate::fingerprint::Scan::Prompt;
            greeter.fingerprint_notice = false;
            ui.password.clear();
            ui.error = None;
            ui.phase = ui::Phase::Checking;
            let _ = requests.send(greetd::Request::Fingerprint);
        }
        ui::Message::Face if greeter.offers_face() => {
            greeter.face_waiting = true;
            greeter.notice = None;
            greeter.fingerprint_notice = false;
            ui.password.clear();
            ui.error = None;
            ui.phase = ui::Phase::Checking;
            let _ = requests.send(greetd::Request::Face);
        }
        ui::Message::PreviousUser | ui::Message::NextUser if users > 1 => {
            let step = if matches!(action, ui::Message::NextUser) {
                1
            } else {
                users - 1
            };
            greeter.user = (greeter.user + step) % users;
            if greeter.power {
                let (language, display) = accounts::preferences(&greeter.users[greeter.user].name);
                greeter.primary_display = display;
                if i18n::select(language) {
                    let selected = greeter.sessions.get(greeter.session).map(|s| s.id.clone());
                    greeter.sessions = accounts::sessions();
                    greeter.session = selected
                        .and_then(|id| greeter.sessions.iter().position(|s| s.id == id))
                        .unwrap_or(0);
                }
            }
            ui.password.clear();
            ui.error = None;
            ui.last_input = Some(Instant::now());
            begin(ui, requests);
        }
        ui::Message::NextSession if !greeter.sessions.is_empty() => {
            greeter.session = (greeter.session + 1) % greeter.sessions.len();
            ui.last_input = Some(Instant::now());
        }
        ui::Message::PowerOff | ui::Message::Restart | ui::Message::Sleep if greeter.power => {
            let verb = match action {
                ui::Message::PowerOff => "poweroff",
                ui::Message::Sleep => "suspend",
                _ => "reboot",
            };
            let _ = std::process::Command::new("systemctl")
                .arg(verb)
                .stdin(std::process::Stdio::null())
                .spawn();
        }
        _ => {}
    }
}

pub(super) fn launch(ui: &mut ui::Ui, requests: &mpsc::Sender<greetd::Request>) {
    let Some(session) = ui
        .greeter
        .as_ref()
        .and_then(|g| g.sessions.get(g.session))
        .cloned()
    else {
        let _ = greetd_failure(
            ui,
            tr("shell-no-desktop-session-is-installed").into(),
            requests,
        );
        return;
    };
    let command = match session.command() {
        Ok(command) => command,
        Err(reason) => {
            let _ = greetd_failure(
                ui,
                tr!("shell-can-t-be-started", "arg0" => session.name, "arg1" => reason),
                requests,
            );
            return;
        }
    };
    let desktop = if session.desktop_names.is_empty() {
        session.id.clone()
    } else {
        session.desktop_names.clone()
    };
    let _ = requests.send(greetd::Request::Launch {
        command,
        env: vec![
            "XDG_SESSION_TYPE=wayland".into(),
            format!("XDG_SESSION_DESKTOP={}", session.id),
            format!("XDG_CURRENT_DESKTOP={desktop}"),
        ],
    });
}

fn greetd_failure(
    ui: &mut ui::Ui,
    message: String,
    requests: &mpsc::Sender<greetd::Request>,
) -> bool {
    if matches!(ui.phase, ui::Phase::Leaving(_)) {
        ui.started = Instant::now();
    }
    ui.phase = ui::Phase::Idle;
    ui.password.clear();
    ui.error = Some((message, Instant::now()));
    ui.last_input = Some(Instant::now());
    begin(ui, requests);
    false
}

pub(super) fn greeter_event(
    ui: &mut ui::Ui,
    event: greetd::Event,
    requests: &mpsc::Sender<greetd::Request>,
    launching: &mut bool,
) -> bool {
    match event {
        greetd::Event::Prompt { text, secret } => {
            if ui.phase == ui::Phase::Checking {
                // PAM asks again (a new password, a second factor).
                ui.phase = ui::Phase::Idle;
                ui.last_input = Some(Instant::now());
            }
            if let Some(greeter) = ui.greeter.as_mut() {
                greeter.fingerprint_waiting = false;
                greeter.face_waiting = false;
                greeter.prompt = Some((text, secret));
            }
        }
        greetd::Event::Notice(text) => {
            if let Some(greeter) = ui.greeter.as_mut() {
                greeter.fingerprint_notice = greeter.fingerprint_waiting;
                greeter.notice = Some(if greeter.face_waiting {
                    face_notice(&text).into()
                } else if greeter.fingerprint_waiting {
                    let (scan, text) = crate::fingerprint::guidance(&text);
                    greeter.scan = scan;
                    text
                } else {
                    text
                });
            }
        }
        greetd::Event::FingerprintUnavailable
            if ui.greeter.as_ref().is_some_and(|g| g.face_waiting) =>
        {
            if let Some(greeter) = ui.greeter.as_mut() {
                greeter.face_waiting = false;
                greeter.prompt = None;
                greeter.face = greeter
                    .users
                    .get(greeter.user)
                    .is_some_and(|user| enzui_shell::face_unlock::greeter_ready(user.uid));
                let said = greeter.notice.take();
                greeter.notice = Some(match said {
                    Some(text) if greeter.face => text,
                    _ if greeter.face => tr("shell-face-greeter-not-recognized").into(),
                    _ => tr("shell-face-password-required").into(),
                });
                if !greeter.offers_face() && ui.target == ui::Target::Face {
                    ui.target = ui::Target::Field;
                }
            }
            ui.phase = ui::Phase::Idle;
            ui.last_input = Some(Instant::now());
        }
        greetd::Event::FingerprintUnavailable => {
            if let Some(greeter) = ui.greeter.as_mut() {
                greeter.fingerprint_waiting = false;
                greeter.prompt = None;
                greeter.fingerprint = greeter
                    .users
                    .get(greeter.user)
                    .is_some_and(|user| enzui_shell::fingerprint::startup_for(user.uid));
                greeter.notice = Some(
                    tr(fingerprint_outcome(
                        greeter.fingerprint,
                        greeter.notice.is_some().then_some(greeter.scan),
                    ))
                    .into(),
                );
                greeter.fingerprint_notice = true;
                if !greeter.offers_fingerprint() && ui.target == ui::Target::Fingerprint {
                    ui.target = ui::Target::Field;
                }
            }
            ui.phase = ui::Phase::Idle;
            ui.last_input = Some(Instant::now());
        }
        greetd::Event::Failed(failure) => {
            ui.phase = ui::Phase::Idle;
            ui.password.clear();
            let message = match failure {
                greetd::Failure::Password => tr("shell-incorrect-password-try-again").into(),
                greetd::Failure::AccountRefused => {
                    tr("shell-this-account-can-t-sign-in-right-now").into()
                }
                greetd::Failure::LockedOut(lockout) => crate::faillock::message(lockout),
            };
            ui.error = Some((message, Instant::now()));
            if let Some(greeter) = ui.greeter.as_mut() {
                greeter.fingerprint_waiting = false;
                greeter.face_waiting = false;
                greeter.prompt = None;
            }
        }
        greetd::Event::Authenticated => {
            if let Some(greeter) = ui.greeter.as_mut() {
                greeter.fingerprint_waiting = false;
                greeter.face_waiting = false;
            }
            ui.phase = ui::Phase::Leaving(Instant::now());
        }
        greetd::Event::Launched => {
            if let Some(greeter) = ui.greeter.as_ref()
                && let (Some(user), Some(session)) = (
                    greeter.users.get(greeter.user),
                    greeter.sessions.get(greeter.session),
                )
            {
                accounts::remember(&user.name, &session.id);
            }
            return true;
        }
        greetd::Event::Error(text) => {
            *launching = false;
            return greetd_failure(ui, text, requests);
        }
    }
    false
}

// The wake socket becomes readable only after the message can be received.
pub(super) fn ringing<T: Send + 'static>(
    replies: mpsc::Receiver<T>,
) -> (mpsc::Receiver<T>, Option<std::os::unix::net::UnixStream>) {
    let (forward, events) = mpsc::channel();
    let Some((wake, ring)) = std::os::unix::net::UnixStream::pair()
        .ok()
        .filter(|(wake, ring)| {
            wake.set_nonblocking(true).is_ok() && ring.set_nonblocking(true).is_ok()
        })
    else {
        std::thread::spawn(move || {
            for reply in replies {
                if forward.send(reply).is_err() {
                    break;
                }
            }
        });
        return (events, None);
    };
    std::thread::spawn(move || {
        for reply in replies {
            if forward.send(reply).is_err() {
                break;
            }
            // A full socket already holds a wake the loop has not read.
            let _ = (&ring).write(&[1]);
        }
    });
    (events, Some(wake))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;

    // The reply must be queued before waking the event loop.
    #[test]
    fn a_greetd_reply_wakes_the_loop() {
        let (replies_tx, replies) = mpsc::channel();
        let (events, wake) = ringing(replies);
        let wake = wake.expect("a socket pair");
        let mut fds = [rustix::event::PollFd::new(
            &wake,
            rustix::event::PollFlags::IN,
        )];
        let quick = rustix::event::Timespec {
            tv_sec: 0,
            tv_nsec: 50_000_000,
        };
        assert_eq!(rustix::event::poll(&mut fds, Some(&quick)).ok(), Some(0));

        replies_tx.send(7_u8).expect("forwarder alive");
        let long = rustix::event::Timespec {
            tv_sec: 5,
            tv_nsec: 0,
        };
        assert_eq!(rustix::event::poll(&mut fds, Some(&long)).ok(), Some(1));
        assert_eq!(events.try_recv().ok(), Some(7));
        let mut drained = [0_u8; 8];
        assert_eq!((&wake).read(&mut drained).ok(), Some(1));
    }

    #[test]
    fn a_refused_account_is_not_reported_as_a_wrong_password() {
        let (requests, _) = mpsc::channel();
        let mut launching = false;
        let mut ui = ui::Ui::new("Fixture".into(), true);
        greeter_event(
            &mut ui,
            greetd::Event::Failed(greetd::Failure::AccountRefused),
            &requests,
            &mut launching,
        );
        assert_eq!(ui.status(), "This account can't sign in right now.");
        greeter_event(
            &mut ui,
            greetd::Event::Failed(greetd::Failure::Password),
            &requests,
            &mut launching,
        );
        assert_eq!(ui.status(), "Incorrect password. Try again.");
        for (minutes, expected) in [
            (Some(10), "Too many attempts. Try again in 10 minutes."),
            (Some(1), "Too many attempts. Try again in 1 minute."),
            (None, "Too many attempts. Try again later."),
        ] {
            greeter_event(
                &mut ui,
                greetd::Event::Failed(greetd::Failure::LockedOut(crate::faillock::Lockout {
                    minutes,
                })),
                &requests,
                &mut launching,
            );
            assert_eq!(ui.status().replace(['\u{2068}', '\u{2069}'], ""), expected);
        }
    }

    #[test]
    fn an_ended_scan_explains_itself() {
        use crate::fingerprint::Scan;
        assert_eq!(
            fingerprint_outcome(false, Some(Scan::NoMatch)),
            "shell-fingerprint-not-recognized"
        );
        assert_eq!(
            fingerprint_outcome(true, Some(Scan::NoMatch)),
            "shell-fingerprint-greeter-try-again"
        );
        assert_eq!(
            fingerprint_outcome(true, Some(Scan::TimedOut)),
            "shell-fingerprint-timed-out-sign-in"
        );
        assert_eq!(fingerprint_outcome(true, None), "shell-fingerprint-paused");
        assert_eq!(
            fingerprint_outcome(true, Some(Scan::Prompt)),
            "shell-fingerprint-paused"
        );
    }

    #[test]
    fn a_refused_face_attempt_explains_and_returns_to_the_password() {
        let (requests, _) = mpsc::channel();
        let mut launching = false;
        let mut ui = ui::Ui::new("Fixture".into(), true);
        ui.phase = ui::Phase::Checking;
        ui.greeter = Some(ui::Greeter {
            users: Vec::new(),
            user: 0,
            primary_display: None,
            sessions: Vec::new(),
            session: 0,
            prompt: None,
            notice: None,
            fingerprint: false,
            fingerprint_waiting: false,
            scan: crate::fingerprint::Scan::Prompt,
            fingerprint_notice: false,
            face: true,
            face_waiting: true,
            power: false,
            existing: None,
        });
        assert_eq!(ui.question().0, tr("shell-face-looking"));
        greeter_event(
            &mut ui,
            greetd::Event::Notice("Camera image is too dark for detection".into()),
            &requests,
            &mut launching,
        );
        assert_eq!(
            ui.greeter.as_ref().and_then(|g| g.notice.as_deref()),
            Some(tr("shell-face-lock-dark"))
        );
        greeter_event(
            &mut ui,
            greetd::Event::FingerprintUnavailable,
            &requests,
            &mut launching,
        );
        let greeter = ui.greeter.as_ref().unwrap();
        assert!(!greeter.face_waiting);
        assert_eq!(ui.phase, ui::Phase::Idle);
        // Without a ready receipt for the account, face sign-in waits for the password.
        assert!(!greeter.face);
        assert_eq!(greeter.notice.as_deref(), Some(tr("shell-face-password-required")));
    }

    #[test]
    fn a_waiting_scan_shows_localized_guidance() {
        let (requests, _) = mpsc::channel();
        let mut launching = false;
        let mut ui = ui::Ui::new("Fixture".into(), true);
        ui.greeter = Some(ui::Greeter {
            users: Vec::new(),
            user: 0,
            primary_display: None,
            sessions: Vec::new(),
            session: 0,
            prompt: None,
            notice: None,
            fingerprint: true,
            fingerprint_waiting: true,
            scan: crate::fingerprint::Scan::Prompt,
            fingerprint_notice: false,
            face: false,
            face_waiting: false,
            power: false,
            existing: None,
        });
        greeter_event(
            &mut ui,
            greetd::Event::Notice("Place your right index finger on the fingerprint reader".into()),
            &requests,
            &mut launching,
        );
        assert_eq!(ui.question().0, "Waiting for fingerprint…");
        assert_eq!(ui.status(), "Touch the fingerprint reader");
        greeter_event(
            &mut ui,
            greetd::Event::Notice("Failed to match fingerprint".into()),
            &requests,
            &mut launching,
        );
        assert_eq!(ui.status(), "Fingerprint not recognized. Try again.");

        ui.target = ui::Target::Fingerprint;
        greeter_event(
            &mut ui,
            greetd::Event::FingerprintUnavailable,
            &requests,
            &mut launching,
        );
        assert_eq!(ui.target, ui::Target::Field);
    }
}
