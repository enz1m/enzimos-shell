//! Opt-in account-local screen-time history; retains two weeks and deletes history when
//! disabled.

use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const DAYS: usize = 14;
const APPS: usize = 40;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Day {
    /// Seconds unlocked.
    pub total: u32,
    /// Seconds each app (by window class) had the focus.
    pub apps: BTreeMap<String, u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct History {
    version: u32,
    /// By local date, `YYYY-MM-DD`.
    pub days: BTreeMap<String, Day>,
}

#[must_use]
pub fn path() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
        })?;
    Some(state.join("enzimos/screen-time.json"))
}

#[must_use]
pub fn load(path: &Path) -> History {
    let read = || -> std::io::Result<Vec<u8>> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        if !file.metadata()?.is_file() {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        let mut bytes = Vec::new();
        file.take(256 * 1024 + 1).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let mut history = read()
        .ok()
        .filter(|bytes| bytes.len() <= 256 * 1024)
        .and_then(|bytes| serde_json::from_slice::<History>(&bytes).ok())
        .filter(|history| history.version == 1)
        .unwrap_or_default();
    history.days.retain(|date, day| {
        if date_label(date).is_none() {
            return false;
        }
        day.total = day.total.min(86_400);
        day.apps.retain(|class, seconds| {
            *seconds = (*seconds).min(86_400);
            valid_class(class)
        });
        while day.apps.len() > APPS {
            day.apps.pop_last();
        }
        true
    });
    while history.days.len() > DAYS {
        history.days.pop_first();
    }
    history
}

fn valid_class(class: &str) -> bool {
    !class.is_empty() && class.len() <= 128 && !class.chars().any(char::is_control)
}

/// Returns `MM-DD` only for canonical, valid `YYYY-MM-DD` calendar dates.
pub fn date_label(date: &str) -> Option<&str> {
    let bytes = date.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes
            .iter()
            .enumerate()
            .any(|(i, b)| i != 4 && i != 7 && !b.is_ascii_digit())
        || chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_err()
    {
        return None;
    }
    date.get(5..)
}

/// Adds `seconds` of unlocked time on a valid local `YYYY-MM-DD` date; invalid dates are ignored.
pub fn add(history: &mut History, date: &str, app: Option<&str>, seconds: u32) {
    if date_label(date).is_none() {
        return;
    }
    history.version = 1;
    let day = history.days.entry(date.to_owned()).or_default();
    day.total = day.total.saturating_add(seconds).min(86_400);
    if let Some(app) = app.filter(|class| valid_class(class))
        && (day.apps.contains_key(app) || day.apps.len() < APPS)
    {
        let used = day.apps.entry(app.to_owned()).or_default();
        *used = used.saturating_add(seconds).min(86_400);
    }
    while history.days.len() > DAYS {
        let oldest = history.days.keys().next().cloned().unwrap_or_default();
        history.days.remove(&oldest);
    }
}

pub fn save(path: &Path, history: &History) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(history)?;
    enzui_core::atomic_state::save_atomic_raw(path, &bytes)
}

/// The desktop's own surfaces (bar, launcher, dialogs) are not apps.
#[must_use]
pub fn counts_as_app(class: &str) -> bool {
    !crate::shell_ids::is_shell_component(class) || class == "dev.enzim.Settings"
}

/// Records one interval (blocking).
pub fn record(app: Option<&str>, seconds: u32) -> Result<(), String> {
    let path = path().ok_or_else(|| tr("shell-no-state-folder"))?;
    let mut history = load(&path);
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    add(
        &mut history,
        &today,
        app.filter(|class| counts_as_app(class)),
        seconds,
    );
    save(&path, &history).map_err(|_| tr("shell-screen-time-could-not-be-saved").into())
}

/// Deletes the history.
pub fn forget() {
    if let Some(path) = path() {
        let _ = std::fs::remove_file(path);
    }
}

/// "2 h 05 min" / "35 min".
#[must_use]
pub fn duration_text(seconds: u32) -> String {
    let minutes = seconds / 60;
    if minutes >= 60 {
        tr!("shell-h-min-2", "arg0" => format!("{:}", minutes / 60), "arg1" => format!("{:02}", minutes % 60))
    } else {
        tr!("shell-min-3", "arg0" => format!("{:}", minutes))
    }
}
