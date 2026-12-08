//! Explains, once at the next login, a previous desktop session that ended unexpectedly.
//!
//! The session launcher leaves `$XDG_STATE_HOME/enzui/session-ended.json` after a compositor
//! crash or a Shell crash loop. It holds only the kind of ending; the logs stay in the launcher's
//! private failure bundles.

use crate::i18n::tr;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// The Shell kept exiting, so the login was ended.
    ShellKeptExiting,
    /// The compositor stopped, closing every app.
    DesktopStopped,
}

impl Ending {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
        if value.get("schema").and_then(serde_json::Value::as_u64) != Some(1) {
            return None;
        }
        match value.get("failure")?.as_str()? {
            "shell-keeps-exiting" => Some(Self::ShellKeptExiting),
            "compositor-crashed" | "compositor-ended-abnormally" => Some(Self::DesktopStopped),
            _ => None,
        }
    }

    #[must_use]
    pub fn summary(self) -> &'static str {
        tr("shell-session-ended-title")
    }

    #[must_use]
    pub fn body(self) -> &'static str {
        match self {
            Self::ShellKeptExiting => tr("shell-session-ended-shell-body"),
            Self::DesktopStopped => tr("shell-session-ended-desktop-body"),
        }
    }
}

fn path() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
        })?;
    Some(state.join("enzui/session-ended.json"))
}

/// Reads the launcher's notice. Only a small, private regular file owned by this user counts.
fn read(path: &Path) -> Option<Ending> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .ok()?;
    let info = file.metadata().ok()?;
    if !info.is_file()
        || info.uid() != rustix::process::getuid().as_raw()
        || info.mode() & 0o077 != 0
        || info.nlink() != 1
    {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= 4096).then_some(())?;
    Ending::parse(&bytes)
}

/// Takes the notice, if any; once it has been shown, `forget` removes it.
fn take(path: &Path) -> Option<Ending> {
    let ending = read(path);
    if ending.is_none() && path.symlink_metadata().is_ok_and(|info| !info.is_dir()) {
        let _ = std::fs::remove_file(path);
    }
    ending
}

static EXPLAINED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Shows the previous session's unexpected ending, then forgets it. Retried on later polls until
/// the notification is accepted.
pub async fn explain_previous() -> Result<(), String> {
    use std::sync::atomic::Ordering;
    if EXPLAINED.load(Ordering::Relaxed) {
        return Ok(());
    }
    let Some(path) = path() else {
        EXPLAINED.store(true, Ordering::Relaxed);
        return Ok(());
    };
    let Some(ending) = take(&path) else {
        // The launcher writes the notice only after a session ends.
        EXPLAINED.store(true, Ordering::Relaxed);
        return Ok(());
    };
    notify(ending).await?;
    EXPLAINED.store(true, Ordering::Relaxed);
    std::fs::remove_file(&path).map_err(|error| error.to_string())
}

async fn notify(ending: Ending) -> Result<(), String> {
    let connection = zbus::Connection::session()
        .await
        .map_err(|_| tr("shell-no-session-bus").to_owned())?;
    let proxy = zbus::Proxy::new(
        &connection,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    )
    .await
    .map_err(|_| tr("shell-no-notification-service").to_owned())?;
    let mut hints = std::collections::HashMap::<&str, zbus::zvariant::Value<'_>>::new();
    hints.insert("urgency", zbus::zvariant::Value::U8(1));
    hints.insert("category", zbus::zvariant::Value::from("x-enzui.crash"));
    let actions: Vec<&str> = Vec::new();
    let _: u32 = proxy
        .call(
            "Notify",
            &(
                "Problem reports",
                0u32,
                "bug",
                ending.summary(),
                ending.body(),
                actions,
                hints,
                -1i32,
            ),
        )
        .await
        .map_err(|_| tr("shell-the-notification-was-not-accepted").to_owned())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn notice(dir: &Path, text: &str, mode: u32) -> PathBuf {
        let path = dir.join("session-ended.json");
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    #[test]
    fn reads_each_launcher_ending() {
        let dir = tempfile::tempdir().unwrap();
        for (failure, ending) in [
            ("shell-keeps-exiting", Ending::ShellKeptExiting),
            ("compositor-crashed", Ending::DesktopStopped),
            ("compositor-ended-abnormally", Ending::DesktopStopped),
        ] {
            let path = notice(
                dir.path(),
                &format!(r#"{{"schema":1,"failure":"{failure}"}}"#),
                0o600,
            );
            assert_eq!(take(&path), Some(ending));
            assert!(path.exists(), "kept until the notice is shown");
        }
    }

    #[test]
    fn discards_unknown_or_unsafe_notices() {
        let dir = tempfile::tempdir().unwrap();
        for (text, mode) in [
            (r#"{"schema":1,"failure":"startup-failed"}"#, 0o600),
            (r#"{"schema":2,"failure":"compositor-crashed"}"#, 0o600),
            ("not json", 0o600),
            (r#"{"schema":1,"failure":"compositor-crashed"}"#, 0o644),
        ] {
            let path = notice(dir.path(), text, mode);
            assert_eq!(take(&path), None, "{text} {mode:o}");
            assert!(!path.exists());
        }
        let target = notice(
            dir.path(),
            r#"{"schema":1,"failure":"compositor-crashed"}"#,
            0o600,
        );
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(take(&link), None);
        assert!(target.exists() && !link.exists());
    }
}
