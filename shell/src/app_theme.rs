//! Reads and writes per-app mode, accent, and corner overrides alongside the shared theme.
//!
//! Settings preserves unrecognized keys.

use crate::theme_presets::{Corners, corner_tokens};
use enzui_core::app_data::AppId;
use enzui_core::theme_file::registry::TokenValue;
use enzui_core::theme_file::{ModePreference, ThemeDocument, ThemePaths, save_theme_atomic};
use enzui_theme::EnzThemeMode;
use std::path::PathBuf;

/// An enzUI app with a declared desktop identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub name: &'static str,
    pub id: &'static str,
    flatpak: bool,
}

impl Target {
    const fn native(name: &'static str, id: &'static str) -> Self {
        Self {
            name,
            id,
            flatpak: false,
        }
    }
}

pub const SETTINGS: Target = Target::native("Settings", "dev.enzui.Settings");

/// Installed apps known to consume enzUI themes.
pub fn targets() -> Vec<Target> {
    let extra = [
        ("Browser", "org.enzim.Browser"),
        ("Calculator", "org.enzimos.Calculator"),
        ("Calendar", "io.github.enzui.Calendar"),
        ("Mail", "io.github.enzui.Mail"),
        ("Messages", "io.enz.Messages"),
        ("Music", "io.github.enzui.Music"),
        ("Photos", "org.enzimos.Photos"),
        ("Reader", "io.github.enzui.Reader"),
        ("Remote", "io.github.enzui.Remote"),
        ("Store", "io.github.enzui.Store"),
        ("Video", "io.github.enzui.Video"),
    ];
    let known = crate::catalog::APPS
        .iter()
        .filter_map(|app| crate::catalog::desktop_id(app.id).map(|id| (app.name, id)));
    let mut installed: Vec<Target> = known
        .chain(extra)
        .filter(|(_, id)| *id != SETTINGS.id)
        .filter_map(|(name, id)| {
            let entry = crate::search::catalogue::installed_entry(id)?;
            let desktop = std::fs::read_to_string(entry).ok()?;
            let fields = crate::search::catalogue::desktop_fields(&desktop, "[Desktop Entry]");
            Some(Target {
                name,
                id,
                flatpak: fields.get("X-Flatpak") == Some(&id),
            })
        })
        .collect();
    installed.sort_by_cached_key(|target| crate::i18n::label(target.name).to_lowercase());
    installed.dedup_by_key(|target| target.id);
    std::iter::once(SETTINGS).chain(installed).collect()
}

#[derive(Debug, Clone)]
enum Location {
    Native(Option<PathBuf>),
    Flatpak { home: Option<PathBuf>, app: AppId },
}

impl Location {
    fn path(&self, create: bool) -> std::io::Result<(PathBuf, Option<std::os::fd::OwnedFd>)> {
        use rustix::fs::{Mode, OFlags, mkdirat, open, openat};
        use std::{io, os::fd::AsRawFd};
        match self {
            Self::Native(path) => path
                .clone()
                .map(|path| (path, None))
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no configuration folder")),
            Self::Flatpak { home, app } => {
                let home = home
                    .as_deref()
                    .filter(|path| path.is_absolute())
                    .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no home folder"))?;
                let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
                let mut dir = open(home, flags, Mode::empty())?;
                // A sandbox can replace its config entries with links to host paths.
                for part in [".var", "app", app.as_str(), "config", "enzui"] {
                    if create {
                        match mkdirat(&dir, part, Mode::RWXU) {
                            Ok(()) | Err(rustix::io::Errno::EXIST) => {}
                            Err(error) => return Err(error.into()),
                        }
                    }
                    dir = openat(&dir, part, flags | OFlags::NOFOLLOW, Mode::empty())?;
                }
                let path = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))
                    .join(format!("{}.toml", app.as_str()));
                Ok((path, Some(dir)))
            }
        }
    }

    fn read(&self) -> std::io::Result<String> {
        use std::io::{self, Read};
        use std::os::unix::fs::OpenOptionsExt;
        let (path, _dir) = self.path(false)?;
        let mut flags = rustix::fs::OFlags::NONBLOCK;
        if matches!(self, Self::Flatpak { .. }) {
            flags |= rustix::fs::OFlags::NOFOLLOW;
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(flags.bits() as i32)
            .open(path)?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "theme is not a regular file",
            ));
        }
        let mut text = String::new();
        let limit = enzui_core::theme_file::MAX_THEME_FILE_BYTES;
        file.take(limit + 1).read_to_string(&mut text)?;
        if text.len() as u64 > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "theme file is too large",
            ));
        }
        Ok(text)
    }
}

/// What an application's file decides; `None` follows the shared theme.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Style {
    pub mode: Option<ModePreference>,
    pub accent: Option<iced::Color>,
    pub corners: Option<Corners>,
}

/// One change to an application's style.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Change {
    Mode(Option<ModePreference>),
    Accent(Option<iced::Color>),
    Corners(Option<Corners>),
}

/// An application's theme file as Settings holds it between edits.
#[derive(Debug, Clone)]
pub struct File {
    location: Location,
    document: ThemeDocument,
    /// Why the file is left alone: it exists but cannot be read.
    unusable: Option<String>,
}

impl File {
    /// The user's theme file for `app`, empty when there is none yet.
    pub fn read(paths: &ThemePaths, target: Target) -> Self {
        let id = AppId::new(target.id).ok();
        let location = match id {
            Some(app) if target.flatpak => Location::Flatpak {
                home: std::env::var_os("HOME").map(PathBuf::from),
                app,
            },
            id => Location::Native(id.and_then(|id| paths.app_user_path(&id))),
        };
        let (document, unusable) = match location.read() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                (ThemeDocument::empty(), None)
            }
            Err(error) => (ThemeDocument::empty(), Some(error.to_string())),
            Ok(text) => match ThemeDocument::parse(&text) {
                Ok(document) => (document, None),
                Err(error) => (ThemeDocument::empty(), Some(error.to_string())),
            },
        };
        Self {
            location,
            document,
            unusable,
        }
    }

    pub fn unusable(&self) -> Option<&str> {
        self.unusable.as_deref()
    }

    pub fn style(&self) -> Style {
        let number = |path| match self.document.get(path, EnzThemeMode::Dark) {
            Some(TokenValue::Number(value)) => Some(*value),
            _ => None,
        };
        Style {
            mode: self
                .document
                .declares_mode()
                .then(|| self.document.mode_preference()),
            accent: match self.document.get("palette.accent", EnzThemeMode::Dark) {
                Some(TokenValue::Color(color)) => Some(*color),
                _ => None,
            },
            corners: number("radius.md").map(Corners::nearest),
        }
    }

    /// Apply `change`; false when the file is left alone or refused it.
    pub fn apply(&mut self, change: Change) -> bool {
        if self.unusable.is_some() {
            return false;
        }
        let document = &mut self.document;
        match change {
            Change::Mode(Some(mode)) => document.set_mode_preference(mode),
            Change::Mode(None) => document.clear_mode_preference(),
            Change::Accent(accent) => {
                for mode in [EnzThemeMode::Light, EnzThemeMode::Dark] {
                    match accent {
                        Some(color) => {
                            if !document.set("palette.accent", mode, TokenValue::Color(color)) {
                                return false;
                            }
                        }
                        None => {
                            let _ = document.clear("palette.accent", mode);
                        }
                    }
                }
            }
            Change::Corners(corners) => {
                for (path, value) in corner_tokens(corners.unwrap_or_default()) {
                    match corners {
                        Some(_) => {
                            if !document.set(path, EnzThemeMode::Dark, TokenValue::Number(value)) {
                                return false;
                            }
                        }
                        None => {
                            let _ = document.clear(path, EnzThemeMode::Dark);
                        }
                    }
                }
            }
        }
        true
    }

    /// Write the file. An application that decides nothing has no file, so
    /// it follows the shared theme entirely.
    ///
    /// # Errors
    ///
    /// The file could not be written or removed.
    pub fn save(&self) -> Result<(), String> {
        if self.unusable.is_some() {
            return Err("the file was left untouched".into());
        }
        if self.document.override_count() == 0 && !self.document.declares_mode() {
            return match self
                .location
                .path(false)
                .and_then(|(path, _dir)| std::fs::remove_file(path))
            {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    Err(error.to_string())
                }
                _ => Ok(()),
            };
        }
        let (path, _dir) = self
            .location
            .path(true)
            .map_err(|error| error.to_string())?;
        save_theme_atomic(&path, &self.text()).map_err(|error| error.to_string())
    }

    fn text(&self) -> String {
        let text = self.document.to_toml();
        if !text.starts_with("# enzUI shared theme.") {
            return text;
        }
        let body: String = text
            .lines()
            .skip_while(|line| line.starts_with('#'))
            .map(|line| format!("{line}\n"))
            .collect();
        format!(
            "# This application's own style, layered over theme.toml beside it.\n\
             # Whatever is omitted follows the shared theme.\n{body}"
        )
    }

    /// Follow the shared theme entirely again.
    ///
    /// # Errors
    ///
    /// The file could not be removed.
    pub fn reset(&mut self) -> Result<(), String> {
        self.document = ThemeDocument::empty();
        self.unusable = None;
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flatpak_theme_is_saved_in_its_config_and_cannot_follow_sandbox_links() {
        let home = tempfile::tempdir().unwrap();
        let app = AppId::new("org.example.Player").unwrap();
        let location = Location::Flatpak {
            home: Some(home.path().to_owned()),
            app,
        };
        let mut file = File {
            location,
            document: ThemeDocument::empty(),
            unusable: None,
        };
        assert!(file.apply(Change::Mode(Some(ModePreference::Dark))));
        file.save().unwrap();
        let config = home.path().join(".var/app/org.example.Player/config");
        let text = std::fs::read_to_string(config.join("enzui/org.example.Player.toml")).unwrap();
        assert_eq!(
            ThemeDocument::parse(&text).unwrap().mode_preference(),
            ModePreference::Dark
        );

        std::fs::rename(config.join("enzui"), config.join("retained")).unwrap();
        std::os::unix::fs::symlink(home.path(), config.join("enzui")).unwrap();
        assert!(file.save().is_err());
        assert!(!home.path().join("org.example.Player.toml").exists());
    }
}
