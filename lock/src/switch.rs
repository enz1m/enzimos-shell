//! User switching through dev.enzim.UserSwitch1, preserving locked sessions across VT
//! changes.

use enzimos_shell::i18n::tr;
use std::process::{Command, Stdio};
use std::time::Duration;

const SERVICE: &str = "dev.enzim.UserSwitch1";
const PATH: &str = "/dev/enzim/UserSwitch1";

const DISPATCH: Duration = Duration::from_secs(25);
const QUERY: Duration = Duration::from_secs(10);
const SESSION_QUERY: Duration = Duration::from_secs(3);

fn output(program: &str, args: &[&str], patience: Duration) -> Option<String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + patience;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                let mut out = String::new();
                std::io::Read::read_to_string(child.stdout.as_mut()?, &mut out).ok()?;
                return Some(out);
            }
            Ok(Some(_)) => return None,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn busctl(args: &[&str], patience: Duration) -> Option<String> {
    let timeout = format!("--timeout={}", patience.as_secs());
    let args = [&["--system", timeout.as_str()], args].concat();
    // A little past busctl's own timeout, so its answer is not cut off.
    output("busctl", &args, patience + Duration::from_secs(5))
}

#[must_use]
pub(crate) fn available() -> bool {
    busctl(
        &[
            "call",
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "ListActivatableNames",
        ],
        QUERY,
    )
    .into_iter()
    .chain(busctl(
        &[
            "call",
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "ListNames",
        ],
        QUERY,
    ))
    .any(|names| names.contains(&format!("\"{SERVICE}\"")))
}

pub(crate) fn open_greeter() -> Result<(), String> {
    busctl(&["call", SERVICE, PATH, SERVICE, "OpenGreeter"], DISPATCH)
        .map(drop)
        .ok_or_else(|| tr("shell-another-user-cannot-sign-in-right-now").into())
}

pub(crate) fn activate_existing(id: &str) -> Result<(), String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(tr("shell-unknown-session").into());
    }
    busctl(
        &["call", SERVICE, PATH, SERVICE, "ActivateExisting", "s", id],
        DISPATCH,
    )
    .map(drop)
    .ok_or_else(|| tr("shell-that-session-could-not-be-shown").into())
}

/// A locked session on this seat that can be shown, of `user` or of anyone.
#[must_use]
pub(crate) fn existing_session(user: Option<&str>) -> Option<String> {
    // `--json=short`: `--output` selects journal output, not table JSON.
    let listed = output(
        "loginctl",
        &["list-sessions", "--no-legend", "--json=short"],
        SESSION_QUERY,
    )?;
    let sessions: serde_json::Value = serde_json::from_str(&listed).ok()?;
    sessions
        .as_array()?
        .iter()
        .find_map(|row| {
            let id = row.get("session")?.as_str()?;
            if user.is_some_and(|name| row.get("user").and_then(|v| v.as_str()) != Some(name))
                || row.get("seat").and_then(serde_json::Value::as_str) != Some("seat0")
                || !id.chars().all(|c| c.is_ascii_alphanumeric())
            {
                return None;
            }
            let props = output(
                "loginctl",
                &[
                    "show-session",
                    id,
                    "-p",
                    "Class",
                    "-p",
                    "Type",
                    "-p",
                    "Remote",
                    "-p",
                    "LockedHint",
                    "-p",
                    "State",
                    "-p",
                    "VTNr",
                ],
                SESSION_QUERY,
            )?;
            existing_session_matches(&props).then(|| id.to_owned())
        })
        .filter(|_| available())
}

fn existing_session_matches(props: &str) -> bool {
    let mut class = None;
    let mut kind = None;
    let mut remote = None;
    let mut locked = None;
    let mut state = None;
    let mut vt = None;
    for line in props.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key {
            "Class" => class = Some(value),
            "Type" => kind = Some(value),
            "Remote" => remote = Some(value),
            "LockedHint" => locked = Some(value),
            "State" => state = Some(value),
            "VTNr" => vt = value.parse::<u32>().ok(),
            _ => {}
        }
    }
    class == Some("user")
        && matches!(kind, Some("wayland" | "x11"))
        && remote == Some("no")
        && locked == Some("yes")
        && state != Some("closing")
        && vt.is_some_and(|n| n > 0)
}

#[cfg(test)]
mod tests {
    use super::existing_session_matches;

    #[test]
    fn matches_only_locked_local_graphical_non_closing_sessions() {
        assert!(existing_session_matches(
            "Class=user\nType=wayland\nRemote=no\nLockedHint=yes\nState=online\nVTNr=3\n"
        ));
        assert!(existing_session_matches(
            "Class=user\nType=x11\nRemote=no\nLockedHint=yes\nState=active\nVTNr=1\n"
        ));
        assert!(!existing_session_matches(
            "Class=user\nType=wayland\nRemote=no\nLockedHint=no\nState=online\nVTNr=3\n"
        ));
        assert!(!existing_session_matches(
            "Class=user\nType=wayland\nRemote=no\nLockedHint=yes\nState=closing\nVTNr=3\n"
        ));
        assert!(!existing_session_matches(
            "Class=user\nType=tty\nRemote=no\nLockedHint=yes\nState=online\nVTNr=2\n"
        ));
        assert!(!existing_session_matches(
            "Class=user\nType=wayland\nRemote=yes\nLockedHint=yes\nState=online\nVTNr=3\n"
        ));
        assert!(!existing_session_matches(
            "Class=user\nType=wayland\nRemote=no\nLockedHint=yes\nState=online\nVTNr=0\n"
        ));
    }
}
