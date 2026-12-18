//! Sends a command to the selected desktop session.
use enzimos_shell::i18n::{self, tr};
use enzimos_shell::shortcuts::{Receiver, open_assistant, open_notifications, open_search};

#[path = "shell_command/session_wait.rs"]
mod session_wait;

fn main() {
    let mut raw = std::env::args_os().skip(1);
    match raw.next().as_deref().and_then(std::ffi::OsStr::to_str) {
        Some("session-wait") => session_wait::run(raw),
        Some("proxy-environment") if raw.len() == 0 => {
            proxy_environment(None);
            return;
        }
        Some("proxy-run") if raw.next().as_deref() == Some(std::ffi::OsStr::new("--")) => {
            if let Some(program) = raw.next() {
                let mut command = std::process::Command::new(program);
                command.args(raw);
                proxy_environment(Some(command));
            }
            std::process::exit(2);
        }
        _ => {}
    }
    i18n::initialize();
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let result = if arguments
        .first()
        .is_some_and(|operation| operation == "notifications")
    {
        Receiver::parse(&arguments[1..]).and_then(open_notifications)
    } else if arguments
        .first()
        .is_some_and(|operation| operation == "search")
    {
        Receiver::parse(&arguments[1..]).and_then(open_search)
    } else if arguments == ["assistant-open"] {
        open_assistant()
    } else {
        Err(
            tr("shell-expected-a-scoped-notifications-search-operation-and-receiver-identity")
                .into(),
        )
    };
    if let Err(error) = result {
        eprintln!("Shell shortcut: {error}");
        std::process::exit(1);
    }
}

fn proxy_environment(command: Option<std::process::Command>) {
    let values = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map(|runtime| runtime.block_on(enzimos_shell::network_proxy::session_environment()))
        .unwrap_or_default();
    if let Some(mut command) = command {
        use std::os::unix::process::CommandExt;
        let error = command.envs(values).exec();
        eprintln!("{error}");
        std::process::exit(126);
    }
    if serde_json::to_writer(std::io::stdout().lock(), &values).is_err() {
        std::process::exit(1);
    }
}
