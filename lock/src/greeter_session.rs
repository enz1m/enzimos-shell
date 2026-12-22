use super::*;
use enzimos_shell::i18n;
use greetd::Lookup;

/// Events delivered to the greeter loop from greetd or system account watchers.
pub(super) enum GreeterEvent {
    Greetd(greetd::Event),
    Users(Vec<accounts::User>),
}

/// Requests to greetd, its replies, and the socket that turns readable when a
/// reply arrives, so a login screen waiting for nothing sleeps.
pub(super) type GreeterLink = (
    mpsc::Sender<greetd::Request>,
    mpsc::Receiver<GreeterEvent>,
    Option<std::os::unix::net::UnixStream>,
);

fn apply_corners(choice: Option<u32>) {
    let policy = choice.unwrap_or(1);
    let command = format!("hl.config({{decoration={{screen_corners={policy}}}}})");
    let program =
        std::env::var_os("ENZUI_HYPR_CONTROL_BIN").unwrap_or_else(|| "enzimos-hyprctl".into());
    if !std::process::Command::new(program)
        .args(["eval", &command])
        .status()
        .is_ok_and(|status| status.success())
    {
        eprintln!("Could not apply login screen corners");
    }
}

pub(super) fn start_greeter(ui: &mut ui::Ui) -> GreeterLink {
    let users = accounts::users();
    let (last_user, last_session) = accounts::last();
    let remembered = last_user.and_then(|n| users.iter().position(|u| u.name == n));
    let user = remembered.unwrap_or(0);
    let preview = std::env::var("ENZUI_SHELL_PLATFORM_PREVIEW").as_deref() == Ok("1");
    let primary_display = if !preview && let Some(account) = users.get(user) {
        let (language, display, corners) = accounts::preferences(&account.name);
        apply_corners(corners);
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
    let (greetd_tx, greetd_rx) = mpsc::channel();
    let (sender, replies) = mpsc::channel();
    std::thread::spawn(move || greetd::run(receiver, greetd_tx));
    let greetd_forward = sender.clone();
    std::thread::spawn(move || {
        for event in greetd_rx {
            if greetd_forward.send(GreeterEvent::Greetd(event)).is_err() {
                break;
            }
        }
    });
    if !preview {
        std::thread::spawn(move || watch_accounts(sender));
    }
    let (events, wake) = ringing(replies);
    let empty = users.is_empty();
    let choosing = users.len() > 1 && remembered.is_none();
    if choosing {
        ui.target = ui::Target::Account(user);
    }
    ui.greeter = Some(ui::Greeter {
        choosing,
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
        pending_users: None,
    });
    if empty {
        ui.error = Some((
            tr("shell-no-user-account-can-sign-in-here").into(),
            Instant::now(),
        ));
    } else if !choosing {
        ui.reveal_prompt(Instant::now());
        begin(ui, &requests, Lookup::Any);
    }
    (requests, events, wake)
}

// The account may already be signed in on this seat (fast user switching). Its own lock screen
// then asks for the password, so every selection looks for its session again.
fn begin(ui: &mut ui::Ui, requests: &mpsc::Sender<greetd::Request>, lookup: Lookup) {
    let Some(greeter) = ui.greeter.as_mut() else {
        return;
    };
    greeter.prompt = None;
    greeter.notice = None;
    greeter.fingerprint = false;
    greeter.fingerprint_waiting = false;
    greeter.scan = crate::fingerprint::Scan::Prompt;
    greeter.fingerprint_notice = false;
    greeter.face = false;
    greeter.face_waiting = false;
    let Some(user) = greeter.users.get(greeter.user) else {
        return;
    };
    greeter.fingerprint = enzimos_shell::fingerprint::startup_supported()
        && enzimos_shell::fingerprint::startup_for(user.uid);
    greeter.face = enzimos_shell::face_unlock::greeter_supported()
        && enzimos_shell::face_unlock::greeter_ready(user.uid);
    let _ = requests.send(greetd::Request::Begin(user.name.clone(), lookup));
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
    ) && ui
        .greeter
        .as_ref()
        .is_some_and(ui::Greeter::biometric_waiting)
    {
        ui.phase = ui::Phase::Idle;
        if let Some(greeter) = ui.greeter.as_mut() {
            greeter.fingerprint_waiting = false;
            greeter.face_waiting = false;
            greeter.fingerprint_notice = false;
        }
        if let Some(pending) = ui.greeter.as_mut().and_then(|g| g.pending_users.take()) {
            let (_, began) = apply_users_inner(ui, pending, requests);
            if !began {
                if ui
                    .greeter
                    .as_ref()
                    .is_some_and(|g| !g.choosing && !g.users.is_empty())
                {
                    begin(ui, requests, Lookup::Own { activate: false });
                } else {
                    let _ = requests.send(greetd::Request::Cancel);
                }
            }
            return;
        }
        begin(ui, requests, Lookup::Own { activate: false });
        return;
    }
    if ui.phase != ui::Phase::Idle {
        return;
    }
    let Some(greeter) = ui.greeter.as_mut() else {
        return;
    };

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
        ui::Message::Accounts => {
            let _ = requests.send(greetd::Request::Cancel);
            if greeter.power {
                apply_users(ui, accounts::users(), requests);
            }
        }
        ui::Message::Account(_) => {
            if greeter.power {
                let (language, display, corners) =
                    accounts::preferences(&greeter.users[greeter.user].name);
                apply_corners(corners);
                greeter.primary_display = display;
                if i18n::select(language) {
                    let selected = greeter.sessions.get(greeter.session).map(|s| s.id.clone());
                    greeter.sessions = accounts::sessions();
                    greeter.session = selected
                        .and_then(|id| greeter.sessions.iter().position(|s| s.id == id))
                        .unwrap_or(0);
                }
            }
            begin(ui, requests, Lookup::Own { activate: true });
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
    ui.fail(message);
    begin(ui, requests, Lookup::Own { activate: false });
    false
}

pub(super) fn greeter_event(
    ui: &mut ui::Ui,
    event: GreeterEvent,
    requests: &mpsc::Sender<greetd::Request>,
    launching: &mut bool,
) -> bool {
    match event {
        GreeterEvent::Greetd(event) => {
            let launched = greetd_event(ui, event, requests, launching);
            if !launched
                && ui.phase == ui::Phase::Idle
                && let Some(pending) = ui.greeter.as_mut().and_then(|g| g.pending_users.take())
            {
                apply_users(ui, pending, requests);
            }
            launched
        }
        GreeterEvent::Users(users) => {
            apply_users(ui, users, requests);
            false
        }
    }
}

fn apply_users(
    ui: &mut ui::Ui,
    users: Vec<accounts::User>,
    requests: &mpsc::Sender<greetd::Request>,
) -> bool {
    apply_users_inner(ui, users, requests).0
}

fn apply_users_inner(
    ui: &mut ui::Ui,
    users: Vec<accounts::User>,
    requests: &mpsc::Sender<greetd::Request>,
) -> (bool, bool) {
    let Some(greeter) = ui.greeter.as_mut() else {
        return (false, false);
    };
    if ui.phase != ui::Phase::Idle {
        if ui.phase == ui::Phase::Checking {
            greeter.pending_users = Some(users);
        }
        return (false, false);
    }
    if greeter.users == users {
        return (false, false);
    }
    let was_empty = greeter.users.is_empty();
    let current = greeter.users.get(greeter.user).map(|u| u.name.clone());
    let preserved = current
        .as_deref()
        .and_then(|name| users.iter().position(|u| u.name == name));
    let removed = current.is_some() && preserved.is_none();
    let empty = users.is_empty();
    let many = users.len() > 1;
    let choosing = greeter.choosing;
    greeter.users = users;
    greeter.user = preserved.unwrap_or(0);
    let mut began = false;
    if empty {
        greeter.choosing = false;
        greeter.prompt = None;
        greeter.notice = None;
        greeter.fingerprint = false;
        greeter.fingerprint_waiting = false;
        greeter.fingerprint_notice = false;
        greeter.face = false;
        greeter.face_waiting = false;
        ui.discard_answer();
        let _ = requests.send(greetd::Request::Cancel);
        ui.error = Some((
            tr("shell-no-user-account-can-sign-in-here").into(),
            Instant::now(),
        ));
    } else if was_empty {
        let idx = greeter.user;
        greeter.choosing = many;
        ui.discard_answer();
        ui.error = None;
        if many {
            ui.target = ui::Target::Account(idx);
        } else {
            ui.target = ui::Target::Field;
            begin(ui, requests, Lookup::Own { activate: false });
            began = true;
        }
    } else if removed {
        let idx = greeter.user;
        greeter.choosing = many;
        ui.discard_answer();
        ui.error = None;
        let _ = requests.send(greetd::Request::Cancel);
        if many {
            ui.target = ui::Target::Account(idx);
        } else {
            ui.target = ui::Target::Field;
            begin(ui, requests, Lookup::Own { activate: false });
            began = true;
        }
    } else if choosing {
        ui.target = ui::Target::Account(greeter.user);
    } else if many && ui.password.is_empty() {
        greeter.choosing = true;
        ui.target = ui::Target::Account(greeter.user);
        let _ = requests.send(greetd::Request::Cancel);
    }
    (true, began)
}

fn watch_accounts(sender: mpsc::Sender<GreeterEvent>) {
    use iced::futures::StreamExt as _;
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    runtime.block_on(async move {
        let Ok(connection) = zbus::Connection::system().await else {
            return;
        };
        let accounts_rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.freedesktop.Accounts")
            .and_then(|b| b.path("/org/freedesktop/Accounts"))
            .map(zbus::match_rule::Builder::build);
        let user_rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.freedesktop.Accounts.User")
            .map(zbus::match_rule::Builder::build);
        let seat_rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.freedesktop.DBus.Properties")
            .and_then(|b| b.member("PropertiesChanged"))
            .and_then(|b| b.path("/org/freedesktop/login1/seat/seat0"))
            .map(zbus::match_rule::Builder::build);
        let mut accounts_stream = match accounts_rule {
            Ok(rule) => zbus::MessageStream::for_match_rule(rule, &connection, Some(16))
                .await
                .ok(),
            Err(_) => None,
        };
        let mut user_stream = match user_rule {
            Ok(rule) => zbus::MessageStream::for_match_rule(rule, &connection, Some(16))
                .await
                .ok(),
            Err(_) => None,
        };
        let mut seat_stream = match seat_rule {
            Ok(rule) => zbus::MessageStream::for_match_rule(rule, &connection, Some(16))
                .await
                .ok(),
            Err(_) => None,
        };
        if accounts_stream.is_none() && user_stream.is_none() && seat_stream.is_none() {
            return;
        }
        loop {
            let notified = tokio::select! {
                msg = async {
                    match accounts_stream.as_mut() {
                        Some(stream) => stream.next().await,
                        None => std::future::pending().await,
                    }
                } => msg.is_some(),
                msg = async {
                    match user_stream.as_mut() {
                        Some(stream) => stream.next().await,
                        None => std::future::pending().await,
                    }
                } => msg.is_some(),
                msg = async {
                    match seat_stream.as_mut() {
                        Some(stream) => stream.next().await,
                        None => std::future::pending().await,
                    }
                } => msg.is_some(),
            };
            if !notified {
                break;
            }
            let users = tokio::task::spawn_blocking(accounts::users)
                .await
                .unwrap_or_default();
            if sender.send(GreeterEvent::Users(users)).is_err() {
                break;
            }
        }
    });
}

fn greetd_event(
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
                    .is_some_and(|user| enzimos_shell::face_unlock::greeter_ready(user.uid));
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
                    .is_some_and(|user| enzimos_shell::fingerprint::startup_for(user.uid));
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
            let message = match failure {
                greetd::Failure::Password => tr("shell-incorrect-password-try-again").into(),
                greetd::Failure::AccountRefused => {
                    tr("shell-this-account-can-t-sign-in-right-now").into()
                }
                greetd::Failure::LockedOut(lockout) => crate::faillock::message(lockout),
            };
            ui.fail(message);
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
        greetd::Event::SignedIn {
            user,
            session,
            activate,
        } => {
            let Some(greeter) = ui.greeter.as_mut().filter(|g| {
                !g.choosing
                    && g.users
                        .get(g.user)
                        .is_some_and(|current| current.name == user)
            }) else {
                return false;
            };
            greeter.fingerprint_waiting = false;
            greeter.face_waiting = false;
            ui.phase = ui::Phase::Idle;
            ui.local(ui::Message::Accounts);
            let _ = requests.send(greetd::Request::Cancel);
            if activate {
                std::thread::spawn(move || {
                    if let Err(error) = switch::activate_existing(&session) {
                        eprintln!("enzimos-greeter: {error}");
                        *SWITCH_FAILED
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(error);
                    }
                });
            }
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

    use ui::{Message, Target};

    fn picker() -> ui::Ui {
        let mut ui = ui::Ui::new(String::new(), true);
        ui.greeter = Some(ui::Greeter {
            users: accounts::parse_users(
                "one:x:1000:1000:One::/bin/sh\ntwo:x:1001:1001:Two::/bin/sh",
                "",
            ),
            choosing: true,
            user: 0,
            primary_display: None,
            sessions: vec![],
            session: 0,
            prompt: None,
            notice: None,
            fingerprint: false,
            fingerprint_waiting: false,
            scan: crate::fingerprint::Scan::Prompt,
            fingerprint_notice: false,
            face: false,
            face_waiting: false,
            power: false,
            pending_users: None,
        });
        ui.target = Target::Account(0);
        ui
    }

    #[test]
    fn picker_keeps_first_background_until_selection() {
        let mut ui = picker();
        let uid = |ui: &ui::Ui| ui.greeter.as_ref().unwrap().background_user().unwrap().uid;
        ui.local(Message::MoveAccount(true));
        assert_eq!(uid(&ui), 1000);
        ui.local(Message::Account(1));
        assert_eq!(uid(&ui), 1001);
        ui.local(Message::Accounts);
        assert_eq!(uid(&ui), 1000);
    }

    #[test]
    fn a_single_locked_account_has_only_a_selectable_tile() {
        let mut ui = picker();
        ui.greeter.as_mut().unwrap().users.truncate(1);
        for _ in 0..2 {
            assert_eq!(ui.local(Message::Accounts), Some(Message::Accounts));
            assert_eq!(ui.targets(), [Target::Account(0)]);
            assert!(!ui.answer_ready());
            assert_eq!(ui.local(Message::Submit), None);
            assert_eq!(ui.local(Message::ToggleKeyboard), None);
            assert_eq!(ui.local(ui.target.message()), Some(Message::Account(0)));
            assert_eq!(ui.target, Target::Field);
        }
    }

    #[test]
    fn choosing_an_account_never_carries_over_an_answer_or_visibility() {
        let mut ui = picker();
        assert_eq!(ui.targets(), [Target::Account(0), Target::Account(1)]);
        ui.local(Message::MoveAccount(true));
        assert_eq!(ui.local(ui.target.message()), Some(Message::Account(1)));
        assert_eq!(ui.display_name(), "Two");
        assert_eq!(ui.target, Target::Field);
        ui.password.push('ő');
        ui.local(Message::Visibility);
        let deadline = ui.visible_until.unwrap();
        assert!(ui.tick(deadline, 0.0));
        assert!(ui.visible_until.is_none());
        ui.local(Message::Visibility);
        assert_eq!(ui.local(Message::Accounts), Some(Message::Accounts));
        assert!(ui.password.is_empty() && ui.visible_until.is_none());
        assert_eq!(ui.target, Target::Account(1));
        assert_eq!(ui.local(Message::Submit), None);
    }

    #[test]
    fn a_refused_account_is_not_reported_as_a_wrong_password() {
        let (requests, _) = mpsc::channel();
        let mut launching = false;
        let mut ui = ui::Ui::new("Fixture".into(), true);
        greetd_event(
            &mut ui,
            greetd::Event::Failed(greetd::Failure::AccountRefused),
            &requests,
            &mut launching,
        );
        assert_eq!(ui.status(), "This account can't sign in right now.");
        ui.dismiss_prompt();
        ui.password.push('ű');
        ui.target = ui::Target::Keyboard;
        ui.phase = ui::Phase::Checking;
        greetd_event(
            &mut ui,
            greetd::Event::Failed(greetd::Failure::Password),
            &requests,
            &mut launching,
        );
        assert_eq!(ui.status(), "Incorrect password. Try again.");
        assert_eq!(ui.target, ui::Target::Field);
        assert!(ui.password.is_empty());
        assert!(ui.prompt_wanted(Instant::now()));
        assert!(ui.tick(Instant::now(), 0.0));
        for (minutes, expected) in [
            (Some(10), "Too many attempts. Try again in 10 minutes."),
            (Some(1), "Too many attempts. Try again in 1 minute."),
            (None, "Too many attempts. Try again later."),
        ] {
            greetd_event(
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
    fn refreshing_users_reveals_newly_added_accounts_without_interrupting_input() {
        let (requests, received) = mpsc::channel();
        let mut ui = picker();
        ui.greeter.as_mut().unwrap().users.truncate(1);
        ui.greeter.as_mut().unwrap().choosing = false;
        let two = accounts::parse_users(
            "one:x:1000:1000:One::/bin/sh\ntwo:x:1001:1001:Two::/bin/sh",
            "",
        );

        assert!(apply_users(&mut ui, two.clone(), &requests));
        assert!(ui.choosing());
        assert_eq!(ui.greeter.as_ref().unwrap().users.len(), 2);
        assert_eq!(ui.target, Target::Account(0));
        assert!(matches!(received.try_recv(), Ok(greetd::Request::Cancel)));
        assert!(!apply_users(&mut ui, two, &requests));

        ui.local(Message::Account(1));
        ui.password.push('a');
        let three = accounts::parse_users(
            "one:x:1000:1000:One::/bin/sh\ntwo:x:1001:1001:Two::/bin/sh\nthree:x:1002:1002:Three::/bin/sh",
            "",
        );
        assert!(apply_users(&mut ui, three, &requests));
        assert!(!ui.choosing());
        assert_eq!(ui.greeter.as_ref().unwrap().user, 1);
        assert_eq!(ui.password, "a");
    }

    #[test]
    fn enabling_only_account_after_empty_start_begins_session_and_clears_error() {
        let (requests, received) = mpsc::channel();
        let mut ui = picker();
        ui.greeter.as_mut().unwrap().users.clear();
        ui.greeter.as_mut().unwrap().choosing = false;
        ui.target = Target::Keyboard;
        ui.error = Some((
            tr("shell-no-user-account-can-sign-in-here").into(),
            Instant::now(),
        ));

        let sole = accounts::parse_users("one:x:1000:1000:One::/bin/sh", "");
        assert!(apply_users(&mut ui, sole, &requests));
        assert!(ui.error.is_none());
        assert!(!ui.choosing());
        assert_eq!(ui.target, Target::Field);
        assert_eq!(ui.display_name(), "One");
        assert!(matches!(
            received.try_recv(),
            Ok(greetd::Request::Begin(ref name, _)) if name == "one"
        ));
    }

    #[test]
    fn losing_selected_account_clears_secret_cancels_conversation_and_defers_while_checking() {
        let (requests, received) = mpsc::channel();
        let mut ui = picker();
        ui.local(Message::Account(1));
        ui.password.push_str("secret");
        ui.local(Message::Visibility);

        let one_left = accounts::parse_users("one:x:1000:1000:One::/bin/sh", "");
        assert!(apply_users(&mut ui, one_left, &requests));
        assert!(ui.password.is_empty());
        assert!(ui.visible_until.is_none());
        assert!(!ui.choosing());
        assert_eq!(ui.target, Target::Field);
        assert_eq!(ui.display_name(), "One");
        assert!(matches!(received.try_recv(), Ok(greetd::Request::Cancel)));
        assert!(matches!(
            received.try_recv(),
            Ok(greetd::Request::Begin(ref name, _)) if name == "one"
        ));

        ui.phase = ui::Phase::Checking;
        let replacement = accounts::parse_users(
            "two:x:1001:1001:Two::/bin/sh\nthree:x:1002:1002:Three::/bin/sh",
            "",
        );
        assert!(!apply_users(&mut ui, replacement, &requests));
        assert_eq!(ui.display_name(), "One");
        assert!(received.try_recv().is_err());

        let mut launching = false;
        greeter_event(
            &mut ui,
            GreeterEvent::Greetd(greetd::Event::Failed(greetd::Failure::Password)),
            &requests,
            &mut launching,
        );
        assert!(ui.choosing());
        assert!(ui.password.is_empty());
        assert_eq!(ui.greeter.as_ref().unwrap().users.len(), 2);
        assert_eq!(ui.target, Target::Account(0));
        assert!(matches!(received.try_recv(), Ok(greetd::Request::Cancel)));
    }

    #[test]
    fn cancelling_biometric_with_queued_users_resets_waiting_and_restarts_session() {
        let (requests, received) = mpsc::channel();
        let mut ui = picker();
        ui.greeter.as_mut().unwrap().users.truncate(1);
        ui.greeter.as_mut().unwrap().choosing = false;
        ui.greeter.as_mut().unwrap().fingerprint = true;
        ui.greeter.as_mut().unwrap().fingerprint_waiting = true;
        ui.phase = ui::Phase::Checking;

        let unchanged = accounts::parse_users("one:x:1000:1000:One::/bin/sh", "");
        assert!(!apply_users(&mut ui, unchanged, &requests));
        assert!(ui.greeter.as_ref().unwrap().pending_users.is_some());

        greeter_action(&mut ui, Message::CancelFingerprint, &requests);
        assert_eq!(ui.phase, ui::Phase::Idle);
        assert!(!ui.greeter.as_ref().unwrap().biometric_waiting());
        assert!(ui.greeter.as_ref().unwrap().pending_users.is_none());
        assert!(matches!(
            received.try_recv(),
            Ok(greetd::Request::Begin(ref name, _)) if name == "one"
        ));
    }

    #[test]
    fn emptying_accounts_disables_biometric_actions() {
        let (requests, received) = mpsc::channel();
        let mut ui = picker();
        ui.greeter.as_mut().unwrap().users.truncate(1);
        ui.greeter.as_mut().unwrap().choosing = false;
        ui.greeter.as_mut().unwrap().fingerprint = true;
        ui.greeter.as_mut().unwrap().face = true;
        assert!(ui.greeter.as_ref().unwrap().offers_fingerprint());
        assert!(ui.greeter.as_ref().unwrap().offers_face());

        assert!(apply_users(&mut ui, Vec::new(), &requests));
        assert!(!ui.greeter.as_ref().unwrap().offers_fingerprint());
        assert!(!ui.greeter.as_ref().unwrap().offers_face());
        assert!(matches!(received.try_recv(), Ok(greetd::Request::Cancel)));

        greeter_action(&mut ui, Message::Fingerprint, &requests);
        greeter_action(&mut ui, Message::Face, &requests);
        assert_eq!(ui.phase, ui::Phase::Idle);
        assert!(received.try_recv().is_err());
    }
}
