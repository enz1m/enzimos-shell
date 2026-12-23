//! Shows a sign-in page: in a throwaway Browser window, or in the default browser.
//!
//! The window is its own Browser process without any profile. It keeps nothing, and
//! it closes when this process drops its end of the pipe.

use crate::i18n::tr;
use std::path::{Path, PathBuf};
use std::process::Stdio;

const BROWSER: &str = "dev.enzim.Browser";
/// The Browser's exit status when the person closed the window.
const CLOSED: i32 = 10;

/// Opens `url` in the person's default browser.
///
/// # Errors
/// No browser can be started.
pub fn open_page(url: &str) -> Result<(), String> {
    std::process::Command::new("/usr/bin/xdg-open")
        .arg(url)
        .current_dir("/")
        .stdin(Stdio::null())
        .spawn()
        .map_err(|_| tr("shell-the-browser-could-not-be-opened").to_owned())?;
    Ok(())
}

/// Whether the Browser that has the temporary window is installed.
#[must_use]
pub fn available() -> bool {
    let folder = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    [
        folder("FLATPAK_USER_DIR")
            .or_else(|| folder("XDG_DATA_HOME").map(|data| data.join("flatpak")))
            .or_else(|| folder("HOME").map(|home| home.join(".local/share/flatpak"))),
        folder("FLATPAK_SYSTEM_DIR").or_else(|| Some("/var/lib/flatpak".into())),
    ]
    .iter()
    .flatten()
    .any(|root: &PathBuf| {
        root.join("app")
            .join(BROWSER)
            .join("current/active")
            .exists()
    })
}

/// The temporary window. Dropping it closes the window.
pub struct Window {
    child: tokio::process::Child,
    _pipe: Option<tokio::process::ChildStdin>,
}

impl Window {
    /// Opens `url` in a temporary window.
    ///
    /// # Errors
    /// The Browser cannot be started.
    pub fn open(url: &str) -> Result<Self, String> {
        let flatpak = Path::new("/usr/bin/flatpak");
        let mut child = tokio::process::Command::new(flatpak)
            .args([
                "run",
                "--die-with-parent",
                // The window needs none of these. Taking away D-Bus names too
                // would stop Flatpak from starting the page renderer.
                "--nofilesystem=xdg-download",
                "--nofilesystem=xdg-run/enzimos-web-logins",
                "--nofilesystem=xdg-run/enzimos-ai-gateway/service.sock",
                BROWSER,
                "--sign-in-window",
                url,
            ])
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .map_err(|_| tr("shell-the-browser-could-not-be-opened").to_owned())?;
        Ok(Self {
            _pipe: child.stdin.take(),
            child,
        })
    }

    /// Waits until the window is gone. An older Browser hands the page to its
    /// normal window and ends at once.
    pub async fn closed(&mut self) -> Closed {
        match self.child.wait().await {
            Ok(status) if status.code() == Some(CLOSED) => Closed::ByPerson,
            Ok(status) if status.success() => Closed::HandedOver,
            _ => Closed::Failed,
        }
    }
}

/// Why the window is gone.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Closed {
    ByPerson,
    HandedOver,
    Failed,
}
