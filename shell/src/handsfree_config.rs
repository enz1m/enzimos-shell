//! Hands-free preferences the agent reads: `$XDG_CONFIG_HOME/enzimos/handsfree.json`.
//!
//! Settings writes the switches here; the model source and the cloud consent live in the AI gateway, which
//! enforces them. Keys this module does not know are kept.

use serde_json::{Map, Value, json};
use std::path::PathBuf;

/// The switches on Settings › Hands-free.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preferences {
    /// Hands-free may start (Super+Shift+H). Off until the person turns it on.
    pub enabled: bool,
    /// Start working on the first words instead of the end of the sentence.
    pub act_while_speaking: bool,
    /// A careful check before reporting a result.
    pub careful_check: bool,
    /// Questions, confirmations and results are also spoken.
    pub voice: bool,
    /// Keep step logs and screen frames for a week, for bug reports.
    pub diagnostics: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            enabled: false,
            act_while_speaking: true,
            careful_check: true,
            voice: false,
            diagnostics: false,
        }
    }
}

/// One switch, by the key the agent reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    Enabled,
    ActWhileSpeaking,
    CarefulCheck,
    Voice,
    Diagnostics,
}

impl Switch {
    fn key(self) -> &'static str {
        match self {
            Self::Enabled => "enabled",
            Self::ActWhileSpeaking => "act_while_speaking",
            Self::CarefulCheck => "verify_thinking",
            Self::Voice => "voice",
            Self::Diagnostics => "diagnostics",
        }
    }
}

#[must_use]
pub fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("enzimos/handsfree.json"))
}

fn read_map(path: &std::path::Path) -> Map<String, Value> {
    std::fs::read(path)
        .ok()
        .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

/// The current switches; defaults for anything missing or unreadable.
#[must_use]
pub fn load() -> Preferences {
    path().map_or_else(Preferences::default, |path| load_from(&path))
}

fn load_from(path: &std::path::Path) -> Preferences {
    let map = read_map(path);
    let defaults = Preferences::default();
    let flag = |switch: Switch, default: bool| {
        map.get(switch.key())
            .and_then(Value::as_bool)
            .unwrap_or(default)
    };
    Preferences {
        enabled: flag(Switch::Enabled, defaults.enabled),
        act_while_speaking: flag(Switch::ActWhileSpeaking, defaults.act_while_speaking),
        careful_check: flag(Switch::CarefulCheck, defaults.careful_check),
        voice: flag(Switch::Voice, defaults.voice),
        diagnostics: flag(Switch::Diagnostics, defaults.diagnostics),
    }
}

/// Sets one switch, replacing the file atomically with mode 0600.
///
/// # Errors
///
/// When the configuration folder or file cannot be written.
pub fn set(switch: Switch, value: bool) -> std::io::Result<Preferences> {
    let path = path().ok_or_else(|| std::io::Error::other("no configuration folder"))?;
    set_in(&path, switch, value)
}

fn set_in(path: &std::path::Path, switch: Switch, value: bool) -> std::io::Result<Preferences> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let folder = path
        .parent()
        .ok_or_else(|| std::io::Error::other("no configuration folder"))?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    let mut map = read_map(path);
    map.insert(switch.key().to_owned(), json!(value));
    let temporary = path.with_extension("json.tmp");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(&serde_json::to_vec_pretty(&Value::Object(map)).unwrap_or_default())?;
    file.sync_all()?;
    std::fs::rename(&temporary, path)?;
    Ok(load_from(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_keep_unknown_keys_and_default_off() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("enzimos/handsfree.json");
        assert_eq!(load_from(&file), Preferences::default());
        assert!(!load_from(&file).enabled);
        std::fs::create_dir_all(folder.path().join("enzimos")).unwrap();
        std::fs::write(&file, r#"{"agent_model": "x"}"#).unwrap();
        let after = set_in(&file, Switch::Enabled, true).unwrap();
        assert!(after.enabled && after.careful_check && after.act_while_speaking);
        let raw = std::fs::read_to_string(folder.path().join("enzimos/handsfree.json")).unwrap();
        assert!(raw.contains("agent_model"), "{raw}");
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(folder.path().join("enzimos/handsfree.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
