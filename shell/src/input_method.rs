//! Fcitx5 service selection from Settings, locale or existing profile.
//! Only installed sessions may change the service; previews leave host services untouched.
//!
//! enzimOS ships a user unit for Fcitx5. Elsewhere an installed `fcitx5`
//! runs as a transient user unit of this desktop.

use enzui_shell::i18n::tr;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const UNIT: &str = "enzimos-input-method.service";
/// The transient unit `fcitx5` runs in where the OS ships no unit.
const TRANSIENT: &str = "enzui-input-method";

fn os_unit() -> bool {
    ["/etc/systemd/user", "/usr/lib/systemd/user"]
        .iter()
        .any(|dir| Path::new(dir).join(UNIT).is_file())
}

// Cache service discovery because Settings can request it every frame.
fn service() -> Option<&'static Service> {
    static SERVICE: OnceLock<Option<Service>> = OnceLock::new();
    SERVICE
        .get_or_init(|| {
            if os_unit() {
                return Some(Service::Unit);
            }
            crate::system_controls::SystemControls::from_environment()
                .tool("fcitx5")
                .map(Service::Program)
        })
        .as_ref()
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Service {
    Unit,
    Program(PathBuf),
}

/// Whether Fcitx5 is installed: the OS's unit or the `fcitx5` program.
#[must_use]
pub fn available() -> bool {
    service().is_some()
}

fn command(service: &Service, on: bool, running: bool) -> Option<Vec<OsString>> {
    let words = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
    match (service, on, running) {
        (Service::Unit, on, _) => Some(words(&[
            "systemctl",
            "--user",
            if on { "start" } else { "stop" },
            "--no-block",
            UNIT,
        ])),
        (Service::Program(_), true, true) | (Service::Program(_), false, false) => None,
        (Service::Program(program), true, false) => {
            let mut command = words(&[
                "systemd-run",
                "--user",
                "--collect",
                "--quiet",
                &format!("--unit={TRANSIENT}"),
            ]);
            command.extend([program.as_os_str().to_owned(), "--replace".into()]);
            Some(command)
        }
        (Service::Program(_), false, true) => Some(words(&[
            "systemctl",
            "--user",
            "stop",
            &format!("{TRANSIENT}.service"),
        ])),
    }
}

/// The automatic choice for `locale` and the text of a Fcitx5 profile.
#[must_use]
pub fn automatic(locale: &str, profile: Option<&str>) -> bool {
    let language = locale.split(['_', '.', '@']).next().unwrap_or_default();
    matches!(language, "zh" | "ja" | "ko" | "yue")
        || profile.is_some_and(|text| {
            let mut item = false;
            text.lines().map(str::trim).any(|line| {
                if line.starts_with('[') {
                    item = line.contains("/Items/");
                    return false;
                }
                item && line
                    .strip_prefix("Name=")
                    .is_some_and(|name| !name.is_empty() && !name.starts_with("keyboard-"))
            })
        })
}

/// Whether the input method should run, given the account's setting.
#[must_use]
pub fn wanted(setting: Option<bool>) -> bool {
    setting.unwrap_or_else(|| {
        let profile = profile_path().and_then(|path| std::fs::read_to_string(path).ok());
        automatic(&locale(), profile.as_deref())
    })
}

/// Whether the input method should run once the profile uses `engine`.
#[must_use]
pub fn wanted_with(setting: Option<bool>, engine: &str) -> bool {
    setting.unwrap_or_else(|| automatic(&locale(), Some(&engine_profile("", engine))))
}

fn locale() -> String {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|v| !v.is_empty()))
        .unwrap_or_default()
}

fn profile_path() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(config.join("fcitx5/profile"))
}

/// The Fcitx5 engines Settings offers, in display order, with their labels.
pub const ENGINES: [(&str, &str); 3] = [
    ("rime", "shell-input-engine-chinese"),
    ("hangul", "shell-input-engine-korean"),
    ("mozc", "shell-input-engine-japanese"),
];

/// The offered engines whose Fcitx5 addon is installed, found once per process.
#[must_use]
pub fn installed_engines() -> &'static [&'static str] {
    static INSTALLED: OnceLock<Vec<&'static str>> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        ENGINES
            .iter()
            .map(|(id, _)| *id)
            .filter(|id| {
                Path::new("/usr/share/fcitx5/inputmethod")
                    .join(format!("{id}.conf"))
                    .is_file()
            })
            .collect()
    })
}

/// The first engine of the profile's first group; `None` for layouts only.
#[must_use]
pub fn profile_engine(profile: &str) -> Option<String> {
    let mut item = false;
    for line in profile.lines().map(str::trim) {
        if line.starts_with('[') {
            item = line.starts_with("[Groups/0/Items/");
        } else if item
            && let Some(name) = line.strip_prefix("Name=")
            && !name.is_empty()
            && !name.starts_with("keyboard-")
        {
            return Some(name.to_owned());
        }
    }
    None
}

/// The first group's default layout.
#[must_use]
pub fn profile_layout(profile: &str) -> Option<String> {
    let mut group = false;
    for line in profile.lines().map(str::trim) {
        if line.starts_with('[') {
            group = line == "[Groups/0]";
        } else if group && let Some(layout) = line.strip_prefix("Default Layout=") {
            return Some(layout.to_owned());
        }
    }
    None
}

/// The engine the account's Fcitx5 profile uses now.
#[must_use]
pub fn current_engine() -> Option<String> {
    let text = std::fs::read_to_string(profile_path()?).ok()?;
    profile_engine(&text)
}

/// The engine (empty for layouts only) and default layout of the account's profile.
#[must_use]
pub fn current_choice() -> (String, String) {
    let text = profile_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    (
        profile_engine(&text).unwrap_or_default(),
        profile_layout(&text).unwrap_or_default(),
    )
}

/// `current_engine` as this process first read it, for views drawn every frame.
#[must_use]
pub fn initial_engine() -> &'static str {
    static INITIAL: OnceLock<String> = OnceLock::new();
    INITIAL.get_or_init(|| current_engine().unwrap_or_default())
}

/// A one-group profile: the layout, then `engine`, which Ctrl+Space switches to.
fn engine_profile(layout: &str, engine: &str) -> String {
    let layout = if layout.is_empty() { "us" } else { layout };
    let mut text = format!(
        "[Groups/0]\nName=Default\nDefault Layout={layout}\nDefaultIM={}\n\n\
         [Groups/0/Items/0]\nName=keyboard-{layout}\nLayout=\n\n",
        if engine.is_empty() {
            format!("keyboard-{layout}")
        } else {
            engine.to_owned()
        }
    );
    if !engine.is_empty() {
        text += &["[Groups/0/Items/1]\nName=", engine, "\nLayout=\n\n"].concat();
    }
    text.push_str("[GroupOrder]\n0=Default\n");
    text
}

/// Replaces the account's Fcitx5 profile with `layout` and `engine` (empty for
/// the layout only), then starts the service again when `on`. Fcitx writes its
/// profile when it exits, so a running instance is stopped first.
pub async fn set_engine(engine: String, layout: String, on: bool) -> Result<(), String> {
    let failed = || tr("shell-the-input-method-could-not-be-changed").to_owned();
    let addon = Path::new("/usr/share/fcitx5/inputmethod").join(format!("{engine}.conf"));
    if !engine.is_empty() && (!ENGINES.iter().any(|(id, _)| *id == engine) || !addon.is_file()) {
        return Err(failed());
    }
    let path = profile_path().ok_or_else(failed)?;
    let unit = match service() {
        Some(Service::Unit) => UNIT.to_owned(),
        Some(Service::Program(_)) => format!("{TRANSIENT}.service"),
        None => return Err(failed()),
    };
    // A unit that is not running is not an error here.
    let _ = run(&[
        "systemctl".into(),
        "--user".into(),
        "stop".into(),
        unit.into(),
    ])
    .await;
    let text = engine_profile(&layout, &engine);
    tokio::task::spawn_blocking(move || {
        let dir = path.parent().ok_or(())?;
        std::fs::create_dir_all(dir).map_err(|_| ())?;
        let staged = dir.join(".profile.enzui");
        std::fs::write(&staged, text).map_err(|_| ())?;
        std::fs::rename(&staged, &path).map_err(|_| ())
    })
    .await
    .ok()
    .and_then(Result::ok)
    .ok_or_else(failed)?;
    if on { apply(true).await } else { Ok(()) }
}

/// Starts or stops the service in the user manager.
pub async fn apply(on: bool) -> Result<(), String> {
    let Some(service) = service() else {
        return Err(tr("shell-the-input-method-could-not-be-changed").to_owned());
    };
    let running = *service != Service::Unit
        && run(&[
            "systemctl".into(),
            "--user".into(),
            "is-active".into(),
            "--quiet".into(),
            format!("{TRANSIENT}.service").into(),
        ])
        .await
        .is_ok();
    match command(service, on, running) {
        Some(command) => run(&command).await,
        None => Ok(()),
    }
}

async fn run(command: &[OsString]) -> Result<(), String> {
    let (program, args) = command
        .split_first()
        .ok_or_else(|| tr("shell-the-input-method-could-not-be-changed").to_owned())?;
    let status = tokio::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .map_err(|_| tr("shell-the-input-method-could-not-be-changed").to_owned())?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| tr("shell-the-input-method-could-not-be-changed").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_engine_profile_selects_the_engine_after_the_layout() {
        let text = engine_profile("de", "rime");
        assert_eq!(profile_engine(&text).as_deref(), Some("rime"));
        assert_eq!(profile_layout(&text).as_deref(), Some("de"));
        assert!(text.contains("Name=keyboard-de"));
        assert!(automatic("en_US.UTF-8", Some(&text)));
        let layout_only = engine_profile("", "");
        assert_eq!(profile_engine(&layout_only), None);
        assert!(layout_only.contains("Name=keyboard-us"));
        assert!(!automatic("en_US.UTF-8", Some(&layout_only)));
    }

    #[test]
    fn the_profile_engine_comes_from_the_first_group() {
        let text = "[Groups/1/Items/0]\nName=mozc\n[Groups/0/Items/0]\nName=keyboard-us\n\
                    [Groups/0/Items/1]\nName=hangul\n";
        assert_eq!(profile_engine(text).as_deref(), Some("hangul"));
    }

    #[test]
    fn fcitx5_runs_in_a_transient_unit_without_the_enzimos_unit() {
        let program = Service::Program("/usr/bin/fcitx5".into());
        let text = |command: Option<Vec<OsString>>| {
            command.map(|words| {
                words
                    .iter()
                    .map(|word| word.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
        };
        assert_eq!(
            text(command(&program, true, false)).as_deref(),
            Some(
                "systemd-run --user --collect --quiet --unit=enzui-input-method /usr/bin/fcitx5 --replace"
            )
        );
        assert_eq!(command(&program, true, true), None);
        assert_eq!(command(&program, false, false), None);
        assert_eq!(
            text(command(&program, false, true)).as_deref(),
            Some("systemctl --user stop enzui-input-method.service")
        );
        assert_eq!(
            text(command(&Service::Unit, true, false)).as_deref(),
            Some("systemctl --user start --no-block enzimos-input-method.service")
        );
    }
}
