//! Desktop launch mode and host-isolation boundaries.
//!
//! Installed and preview modes use managed identities; only preview is nested.
//! ENZUI_SHELL_PLATFORM_PREVIEW independently controls test credentials.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Standalone,
    Preview,
    Installed,
}

impl Mode {
    pub fn from_values(session: Option<&str>, preview: Option<&str>) -> Self {
        match (session, preview) {
            (Some("installed"), _) => Mode::Installed,
            (Some("preview"), _) | (_, Some("1")) => Mode::Preview,
            _ => Mode::Standalone,
        }
    }
    pub fn managed(self) -> bool {
        self != Mode::Standalone
    }
    pub fn nested(self) -> bool {
        self == Mode::Preview
    }
}

/// A separate remote login's desktop: an installed login without a seat, so
/// the machine's drives, lid and sleep are not its to manage.
#[must_use]
pub fn remote() -> bool {
    std::env::var("ENZUI_REMOTE_SESSION").as_deref() == Ok("1")
}

/// This login uses settings that end with it, because the saved ones could not be used.
#[must_use]
pub fn temporary_settings() -> bool {
    let path = |name| std::env::var_os(name).map(std::path::PathBuf::from);
    path("ENZUI_SHELL_SETTINGS")
        .zip(path("ENZUI_HYPR_RUNROOT"))
        .is_some_and(|(settings, runtime)| settings.starts_with(runtime))
}

pub fn mode() -> Mode {
    Mode::from_values(
        std::env::var("ENZUI_DESKTOP_SESSION").ok().as_deref(),
        std::env::var("ENZUI_SHELL_PLATFORM_PREVIEW")
            .ok()
            .as_deref(),
    )
}
