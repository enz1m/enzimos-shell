use enzui_shell::{desktop_session, i18n::tr};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

const TOOL: &str = "/usr/lib/enzui/enzimos-automatic-login";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum State {
    #[default]
    Unsupported,
    Off,
    On,
    AnotherAccount,
    Encrypted,
}

pub(super) async fn state() -> State {
    if desktop_session::mode() != desktop_session::Mode::Installed || desktop_session::remote() {
        return State::Unsupported;
    }
    let mut command = Command::new(TOOL);
    command
        .arg("--status")
        .kill_on_drop(true)
        .stdin(Stdio::null());
    match tokio::time::timeout(Duration::from_secs(8), command.output()).await {
        Ok(Ok(output)) if output.status.success() => match output.stdout.as_slice() {
            b"on\n" => State::On,
            b"off\n" => State::Off,
            b"another-account\n" => State::AnotherAccount,
            b"encrypted\n" => State::Encrypted,
            _ => State::Unsupported,
        },
        _ => State::Unsupported,
    }
}

pub(super) async fn set(enabled: bool) -> Result<State, String> {
    let mut command = Command::new("/usr/bin/pkexec");
    command
        .args([
            "--disable-internal-agent",
            TOOL,
            if enabled { "--enable" } else { "--disable" },
        ])
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match tokio::time::timeout(Duration::from_secs(120), command.status()).await {
        Ok(Ok(status)) if status.success() => Ok(state().await),
        _ => Err(tr("shell-automatic-login-failed").into()),
    }
}
