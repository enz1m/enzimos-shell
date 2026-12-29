//! Services with a switch in Settings: parts of the system and those a person added.

use crate::{i18n::tr, tr};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::process::Command;

const TOOL: &str = "/usr/lib/enzimos-desktop/enzimos-services";
/// Long enough for a password and for a service that is slow to stop.
const DEADLINE: Duration = Duration::from_secs(300);

/// A part of the system that can be turned off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Part {
    Bluetooth,
    LocalAi,
    PhoneLink,
    Printers,
    VoiceTyping,
}

impl Part {
    pub const ALL: [Self; 5] = [
        Self::Bluetooth,
        Self::LocalAi,
        Self::PhoneLink,
        Self::Printers,
        Self::VoiceTyping,
    ];

    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Bluetooth => "bluetooth",
            Self::LocalAi => "local-ai",
            Self::PhoneLink => "phone-link",
            Self::Printers => "printers",
            Self::VoiceTyping => "voice-typing",
        }
    }

    #[must_use]
    pub fn icon(self) -> &'static str {
        match self {
            Self::Bluetooth => "bluetooth",
            Self::LocalAi => "sparkles",
            Self::PhoneLink => "smartphone",
            Self::Printers => "printer",
            Self::VoiceTyping => "mic",
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        tr(match self {
            Self::Bluetooth => "shell-bluetooth",
            Self::LocalAi => "shell-service-local-ai",
            Self::PhoneLink => "shell-phone-link",
            Self::Printers => "shell-service-printers",
            Self::VoiceTyping => "shell-voice-typing",
        })
    }

    #[must_use]
    pub fn description(self) -> &'static str {
        tr(match self {
            Self::Bluetooth => "shell-service-bluetooth-detail",
            Self::LocalAi => "shell-service-local-ai-detail",
            Self::PhoneLink => "shell-service-phone-link-detail",
            Self::Printers => "shell-service-printers-detail",
            Self::VoiceTyping => "shell-service-voice-typing-detail",
        })
    }

    /// What visibly stops, when `devices` are using this part.
    #[must_use]
    pub fn loss(self, devices: &[String]) -> Option<String> {
        if devices.is_empty() {
            return None;
        }
        let devices = devices.join(", ");
        Some(match self {
            Self::Printers => tr!("shell-service-printers-loss", "devices" => devices),
            Self::PhoneLink => tr!("shell-service-phone-link-loss", "devices" => devices),
            _ => tr!("shell-service-bluetooth-loss", "devices" => devices),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    System,
    User,
}

impl Scope {
    fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::User => "user",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Running,
    /// A schedule between two runs.
    Waiting,
    Stopped,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Starts {
    Computer,
    SignIn,
    Schedule,
    Needed,
    Never,
}

/// A service a person added.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Service {
    pub scope: Scope,
    pub id: String,
    pub name: String,
    pub description: String,
    pub units: Vec<String>,
    pub on: bool,
    /// Whether it can start by itself at all.
    pub can_switch: bool,
    pub state: State,
    /// Came along with a package and was never turned on.
    pub unused: bool,
    pub starts: Starts,
    #[serde(default)]
    pub memory: u64,
    /// When a schedule runs next, in seconds since 1970.
    #[serde(default)]
    pub next: Option<i64>,
    /// When it failed, in seconds since 1970, and its last words.
    #[serde(default)]
    pub since: Option<i64>,
    #[serde(default)]
    pub reason: String,
}

impl Service {
    #[must_use]
    pub fn key(&self) -> String {
        format!("{:?}/{}", self.scope, self.id)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    /// The parts this computer has, and whether they are on.
    pub parts: Vec<(Part, bool)>,
    pub services: Vec<Service>,
    /// How each part was before its switch was first used here.
    pub originals: Vec<(Part, bool)>,
}

impl Listing {
    /// The parts that differ from how they were, with their original state.
    #[must_use]
    pub fn changed(&self) -> Vec<(Part, bool)> {
        self.originals
            .iter()
            .copied()
            .filter(|&(part, on)| self.parts.contains(&(part, !on)))
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Run {
    Start,
    Stop,
    Restart,
}

#[derive(Deserialize)]
struct Tool {
    parts: BTreeMap<String, bool>,
    services: Vec<Service>,
}

#[derive(Deserialize)]
struct Refusal {
    error: String,
    #[serde(default)]
    detail: String,
}

#[must_use]
pub fn available() -> bool {
    Path::new(TOOL).is_file()
        && crate::desktop_session::mode() == crate::desktop_session::Mode::Installed
}

/// Why a change was refused, in the words Task Manager uses too.
fn refusal(output: &[u8]) -> String {
    let Ok(refusal) = serde_json::from_slice::<Refusal>(output) else {
        return tr("shell-service-change-failed").into();
    };
    match refusal.error.as_str() {
        "protected:sign-in" => tr("shell-service-protected-sign-in").into(),
        "protected:network" => tr("shell-service-protected-network").into(),
        "protected:updates" => tr("shell-service-protected-updates").into(),
        "protected:recovery" => tr("shell-service-protected-recovery").into(),
        "protected:system" => tr("shell-service-protected-system").into(),
        "held" => tr("shell-service-held").into(),
        _ if !refusal.detail.is_empty() => refusal.detail,
        _ => tr("shell-service-change-failed").into(),
    }
}

async fn tool(command: &mut Command, limit: Duration) -> Result<Vec<u8>, String> {
    let output = command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(limit, output).await {
        Ok(Ok(output)) if output.status.success() => Ok(output.stdout),
        // pkexec reports a dismissed prompt or a refused password this way.
        Ok(Ok(output)) if matches!(output.status.code(), Some(126 | 127)) => {
            Err(tr("shell-service-no-password").into())
        }
        Ok(Ok(output)) => Err(refusal(&output.stdout)),
        Ok(Err(_)) => Err(tr("shell-service-change-failed").into()),
        Err(_) => Err(tr("shell-the-change-took-too-long-nothing-was-confirmed").into()),
    }
}

/// Reads every switch. This runs several commands, so call it in the background.
///
/// # Errors
/// The service list cannot be read.
pub async fn read() -> Result<Listing, String> {
    let output = tool(Command::new(TOOL).arg("list"), Duration::from_secs(30)).await?;
    let tool: Tool = serde_json::from_slice(&output)
        .map_err(|_| tr("shell-service-change-failed").to_owned())?;
    let local_ai = Path::new("/usr/lib/systemd/user/enzimos-inference.service").is_file();
    let phone = if crate::phone_link::can_control_service() {
        let status = tokio::time::timeout(
            Duration::from_secs(5),
            Command::new("/usr/bin/systemctl")
                .args([
                    "--user",
                    "--quiet",
                    "is-enabled",
                    "enzimos-phone-link.service",
                ])
                .stdin(Stdio::null())
                .status(),
        );
        status
            .await
            .ok()
            .and_then(Result::ok)
            .map(|it| it.success())
    } else {
        None
    };
    let parts = Part::ALL
        .into_iter()
        .filter_map(|part| {
            let on = match part {
                Part::Bluetooth | Part::Printers => *tool.parts.get(part.id())?,
                Part::LocalAi => local_ai.then(crate::local_ai::enabled)?,
                Part::VoiceTyping => local_ai.then(crate::local_ai::dictation_enabled)?,
                Part::PhoneLink => phone?,
            };
            Some((part, on))
        })
        .collect();
    let mut services = tool.services;
    services.sort_by_key(|service| service.name.to_lowercase());
    Ok(Listing {
        parts,
        services,
        originals: originals().into_iter().collect(),
    })
}

fn originals_path() -> Option<PathBuf> {
    let absolute = |key| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    absolute("XDG_STATE_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/state")))
        .map(|state| state.join("enzimos/startup-originals.json"))
}

fn originals() -> BTreeMap<Part, bool> {
    originals_path()
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default()
}

/// Notes how parts were before their first change, for "Reset". Losing this only hides "Reset".
fn remember(parts: &[(Part, bool)]) {
    let mut known = originals();
    for &(part, on) in parts {
        known.entry(part).or_insert(!on);
    }
    if let (Some(path), Ok(text)) = (originals_path(), serde_json::to_vec(&known)) {
        let _ = path.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(path, text);
    }
}

/// The devices that stop working when `part` is turned off.
pub async fn devices(part: Part) -> Vec<String> {
    match part {
        Part::Bluetooth | Part::Printers => tool(
            Command::new(TOOL).args(["uses", part.id()]),
            Duration::from_secs(8),
        )
        .await
        .ok()
        .and_then(|output| serde_json::from_slice(&output).ok())
        .unwrap_or_default(),
        Part::PhoneLink => {
            tokio::time::timeout(Duration::from_secs(2), crate::phone_link::presence())
                .await
                .ok()
                .flatten()
                .filter(|phones| phones.connected > 0)
                .map(|phones| {
                    phones
                        .name
                        .unwrap_or_else(|| tr!("shell-service-phones", "count" => phones.connected))
                })
                .into_iter()
                .collect()
        }
        Part::LocalAi | Part::VoiceTyping => Vec::new(),
    }
}

/// `kind` is `part`, or the scope of a service: a service may be named like a part.
async fn change(kind: &str, verb: &str, names: &[String]) -> Result<(), String> {
    let mut command = if kind == "user" {
        Command::new(TOOL)
    } else {
        let mut command = Command::new("/usr/bin/pkexec");
        command.args(["--disable-internal-agent", TOOL]);
        command
    };
    tool(command.args([verb, kind]).args(names), DEADLINE)
        .await
        .map(|_| ())
}

fn verb(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// Turns parts of the system on or off, asking for one password at most.
///
/// # Errors
/// The first change that was not made, in words for the person.
pub async fn set_parts(parts: Vec<(Part, bool)>) -> Result<(), String> {
    remember(&parts);
    for on in [true, false] {
        let system: Vec<String> = parts
            .iter()
            .filter(|(part, wanted)| {
                *wanted == on && matches!(part, Part::Bluetooth | Part::Printers)
            })
            .map(|(part, _)| part.id().to_owned())
            .collect();
        if !system.is_empty() {
            change("part", verb(on), &system).await?;
        }
    }
    for (part, on) in parts {
        match part {
            Part::Bluetooth | Part::Printers => {}
            Part::PhoneLink => crate::phone_link::set_running(on).await?,
            Part::LocalAi | Part::VoiceTyping => tokio::task::spawn_blocking(move || {
                if part == Part::LocalAi {
                    crate::local_ai::set_enabled(on)
                } else {
                    crate::local_ai::set_dictation_enabled(on)
                }
            })
            .await
            .map_err(|_| tr("shell-service-change-failed").to_owned())??,
        }
    }
    Ok(())
}

/// Lets a service start by itself and starts it, or stops it for good.
///
/// # Errors
/// The change was refused or did not hold; the service is as it was before.
pub async fn set_service(service: Service, on: bool) -> Result<(), String> {
    change(service.scope.id(), verb(on), &[service.id]).await
}

/// Starts or stops a service once, without changing whether it starts by itself.
///
/// # Errors
/// The service manager refused or the service failed.
pub async fn run(service: Service, run: Run) -> Result<(), String> {
    let jobs = |kind: &str| -> Vec<String> {
        service
            .units
            .iter()
            .filter(|unit| unit.ends_with(kind))
            .cloned()
            .collect()
    };
    // Stopping takes the sockets along, because a request would start it again.
    let units = match run {
        Run::Stop => [jobs(".service"), jobs(".socket")].concat(),
        Run::Start | Run::Restart => jobs(".service"),
    };
    let units = if units.is_empty() {
        service.units
    } else {
        units
    };
    let verb = match run {
        Run::Start => "start",
        Run::Stop => "stop",
        Run::Restart => "restart",
    };
    change(service.scope.id(), verb, &units).await
}

/// Example services for the Settings preview; nothing is read or changed.
#[must_use]
pub fn demo() -> Listing {
    let service = |scope, id: &str, name: &str, description: &str, units: &[&str]| Service {
        scope,
        id: id.into(),
        name: name.into(),
        description: description.into(),
        units: units.iter().map(|&unit| unit.into()).collect(),
        on: true,
        can_switch: true,
        state: State::Running,
        unused: false,
        starts: match scope {
            Scope::System => Starts::Computer,
            Scope::User => Starts::SignIn,
        },
        memory: 96 << 20,
        next: None,
        since: None,
        reason: String::new(),
    };
    let unused = |id: &str, name: &str, description: &str| Service {
        on: false,
        state: State::Stopped,
        unused: true,
        starts: Starts::Never,
        ..service(
            Scope::System,
            id,
            name,
            description,
            &[&format!("{id}.service")],
        )
    };
    let tomorrow = chrono::Local::now().date_naive() + chrono::Days::new(1);
    let at = |hour, minute| {
        tomorrow
            .and_hms_opt(hour, minute, 0)
            .and_then(|time| time.and_local_timezone(chrono::Local).earliest())
            .map(|time| time.timestamp())
    };
    let parts: Vec<_> = Part::ALL
        .into_iter()
        .map(|part| (part, part != Part::PhoneLink))
        .collect();
    Listing {
        originals: parts.clone(),
        parts,
        services: vec![
            service(
                Scope::System,
                "docker",
                "Docker",
                "Docker Application Container Engine",
                &["docker.service", "docker.socket"],
            ),
            Service {
                state: State::Waiting,
                starts: Starts::Schedule,
                next: at(2, 0),
                ..service(
                    Scope::System,
                    "photo-backup",
                    "Photo backup",
                    "Copies new photos to the home server",
                    &["photo-backup.service", "photo-backup.timer"],
                )
            },
            unused("podman", "Podman", "Podman API Service"),
            unused(
                "podman-auto-update",
                "Podman auto update",
                "Podman auto-update service",
            ),
            Service {
                on: false,
                state: State::Stopped,
                starts: Starts::Never,
                ..service(
                    Scope::System,
                    "postgresql",
                    "PostgreSQL",
                    "PostgreSQL database server",
                    &["postgresql.service"],
                )
            },
            Service {
                state: State::Failed,
                since: at(9, 14).map(|time| time - 86_400),
                reason: "No such file: prices.json".into(),
                ..service(
                    Scope::User,
                    "price-watcher",
                    "Price watcher",
                    "Tells me when a price drops",
                    &["price-watcher.service"],
                )
            },
            service(
                Scope::User,
                "syncthing",
                "Syncthing",
                "Open Source Continuous File Synchronization",
                &["syncthing.service"],
            ),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_says_what_needs_the_service() {
        let words = |output: &str| refusal(output.as_bytes());
        for (reason, needs) in [
            ("sign-in", "sign in"),
            ("network", "network"),
            ("updates", "Updates"),
            ("recovery", "Recovery"),
            ("system", "system"),
        ] {
            let text = words(&format!(r#"{{"error":"protected:{reason}","detail":"x"}}"#));
            assert!(text.contains(needs) && text != "x", "{text}");
        }
        assert_eq!(
            words(r#"{"error":"failed","detail":"Job for x failed"}"#),
            "Job for x failed"
        );
        assert_eq!(words("Traceback"), tr("shell-service-change-failed"));
    }
}
