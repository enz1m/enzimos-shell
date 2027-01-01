use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use std::{
    collections::VecDeque,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Audio {
    pub percent: u8,
    pub muted: bool,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Network {
    pub ethernet: bool,
    pub ethernet_present: bool,
    pub wifi_present: bool,
    pub wifi_connected: bool,
    pub wifi_enabled: Option<bool>,
    /// NetworkManager is expected on this computer, but is not running.
    pub service_unavailable: bool,
    /// A device is setting up its connection.
    pub connecting: bool,
    /// The connected Wi-Fi network's name.
    pub wifi_name: Option<String>,
    /// The name of the network this computer shares its connection on.
    pub hotspot: Option<String>,
    /// NetworkManager's internet check, kept by the shell as it changes.
    pub connectivity: crate::network_connectivity::State,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Brightness {
    pub device: String,
    pub percent: u8,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
    /// Mains or USB power is connected, whether or not the battery charges.
    pub external_power: bool,
    /// The time remaining as shown, from UPower's history of the battery.
    pub estimate: crate::battery_estimate::Estimate,
}
/// The glyph for a battery's charge. Lucide's plain `battery` is an empty
/// outline, so every level names one that shows how full it is.
#[must_use]
pub fn battery_icon(percent: u8, charging: bool) -> &'static str {
    match (charging, percent) {
        (true, _) => "battery-charging",
        (false, 0..=15) => "battery-low",
        (false, 16..=60) => "battery-medium",
        _ => "battery-full",
    }
}
impl Battery {
    #[must_use]
    pub fn icon(&self) -> &'static str {
        battery_icon(self.percent, self.charging)
    }
}
#[derive(Clone, Debug, Default)]
pub struct SystemSnapshot {
    pub audio: Option<Audio>,
    /// The default input's level and mute.
    pub microphone: Option<Audio>,
    pub network: Network,
    pub bluetooth: Option<bool>,
    /// A Bluetooth adapter is present in sysfs, but BlueZ did not answer.
    pub bluetooth_service_unavailable: bool,
    /// The names of the connected Bluetooth devices.
    pub bluetooth_devices: Vec<String>,
    pub phone: Option<crate::phone_link::Presence>,
    pub brightness: Option<Brightness>,
    pub battery: Option<Battery>,
    /// The aggregate battery warning reported by UPower, when available.
    pub battery_warning_level: Option<u32>,
    pub screenshot: bool,
    /// Whether voice typing (`enzimos-dictation`) is installed.
    pub dictation: bool,
    pub lock: bool,
    pub power: bool,
    pub power_mode: Option<crate::power_mode::PowerMode>,
    pub game_mode: Option<crate::game_mode::Status>,
    /// Removable drives connected now; `None` without UDisks2.
    pub drives: Option<Vec<crate::drives::Mounted>>,
    /// Installed sessions may change the power mode and eject drives.
    pub system_writes: bool,
    /// What this computer offers; `None` until known.
    pub platform: Option<crate::platform::Platform>,
}

impl SystemSnapshot {
    pub fn available(&self, action: crate::settings::QuickAction) -> bool {
        use crate::settings::QuickAction;
        match action {
            QuickAction::Network => {
                self.network.ethernet_present
                    || self.network.wifi_present
                    || self.network.service_unavailable
            }
            QuickAction::Bluetooth => self.bluetooth.is_some() || self.bluetooth_service_unavailable,
            QuickAction::Phone => self.phone.is_some() || crate::phone_link::available(),
            QuickAction::Volume => self.audio.is_some(),
            QuickAction::Brightness => self.brightness.is_some(),
            QuickAction::Screenshot => self.screenshot,
            QuickAction::Dictation => self.dictation,
            QuickAction::Lock => self.lock,
            QuickAction::Power => self.power,
            QuickAction::PowerMode => self.power_mode.is_some(),
            QuickAction::GameMode => self.game_mode.is_some(),
            QuickAction::Drives => self.drives.is_some(),
            QuickAction::Appearance
            | QuickAction::Tiling
            | QuickAction::Dnd
            | QuickAction::StayAwake
            | QuickAction::NightLight
            | QuickAction::Keyboard => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Volume(u8, bool),
    Mute(bool),
    MicrophoneMute(bool),
    AudioDevice(crate::audio_devices::Device),
    Brightness(u8),
    Wifi(bool),
    Bluetooth(bool),
    Lock,
    /// Locks, then suspends; only where system power actions are allowed.
    Suspend,
    PowerOff,
    Restart,
    /// Power off or restart although an app's inhibitor lock blocks it;
    /// polkit decides whether that is allowed.
    PowerOffAnyway,
    RestartAnyway,
    LogOut,
    PowerMode(crate::power_mode::Profile),
    GameMode(bool),
    Mount(crate::drives::Mounted),
    Eject(crate::drives::Mounted),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    Audio,
    Brightness,
    Network,
    Bluetooth,
    Drives,
    Profile,
    Game,
    Power,
    Lock,
}

impl Action {
    pub fn lane(&self) -> Lane {
        match self {
            Self::AudioDevice(_) | Self::Volume(..) | Self::Mute(_) | Self::MicrophoneMute(_) => {
                Lane::Audio
            }
            Self::Brightness(_) => Lane::Brightness,
            Self::Wifi(_) => Lane::Network,
            Self::Bluetooth(_) => Lane::Bluetooth,
            Self::Mount(_) | Self::Eject(_) => Lane::Drives,
            Self::PowerMode(_) => Lane::Profile,
            Self::GameMode(_) => Lane::Game,
            Self::Lock => Lane::Lock,
            Self::PowerOff
            | Self::Restart
            | Self::PowerOffAnyway
            | Self::RestartAnyway
            | Self::Suspend
            | Self::LogOut => Lane::Power,
        }
    }
}

#[derive(Default)]
pub struct ActionQueue {
    active: Vec<Action>,
    pending: VecDeque<Action>,
}
impl ActionQueue {
    pub fn busy(&self, lane: Lane) -> bool {
        self.active.iter().any(|action| action.lane() == lane)
    }

    pub fn volume_pending(&self) -> bool {
        self.active
            .iter()
            .chain(&self.pending)
            .any(|action| matches!(action, Action::Volume(..)))
    }

    /// One in flight per feature. Keep the latest value of each slider or
    /// toggle. Never replay a destructive operation after another completes.
    pub fn start(&mut self, action: Action) -> Option<Action> {
        let lane = action.lane();
        if !self.busy(lane) {
            self.active.push(action.clone());
            return Some(action);
        }
        if matches!(lane, Lane::Power | Lane::Lock | Lane::Drives) {
            return None;
        }
        self.pending.retain(|old| match (old, &action) {
            (Action::AudioDevice(a), Action::AudioDevice(b)) => a.kind != b.kind,
            _ => std::mem::discriminant(old) != std::mem::discriminant(&action),
        });
        self.pending.push_back(action);
        None
    }

    pub fn finish(&mut self, lane: Lane) -> Option<Action> {
        self.active.retain(|action| action.lane() != lane);
        let i = self.pending.iter().position(|a| a.lane() == lane)?;
        self.pending.remove(i)
    }
}

#[cfg(test)]
#[test]
fn independent_controls_do_not_wait_for_a_busy_lane() {
    let mut q = ActionQueue::default();
    assert!(q.start(Action::Wifi(true)).is_some());
    assert!(q.start(Action::Volume(10, false)).is_some());
    assert!(q.start(Action::Volume(20, false)).is_none());
    assert!(q.start(Action::Volume(30, false)).is_none());
    assert!(q.start(Action::Brightness(50)).is_some());
    assert!(matches!(
        q.finish(Lane::Audio),
        Some(Action::Volume(30, false))
    ));
    assert!(q.busy(Lane::Network));
}

// Why a system tool call failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    /// The tool ran and refused; carries its last error line, if any.
    Rejected(String),
    Other(String),
}

#[derive(Clone)]
pub struct SystemControls {
    tools: Vec<PathBuf>,
    sysfs: PathBuf,
    pub allow_power: bool,
    /// Reads NetworkManager and BlueZ over the system bus; without it, or
    /// when they do not answer there, their command-line tools are run.
    bus: bool,
    login_compositor: Option<crate::compositor::Compositor>,
}
impl SystemControls {
    /// Whether NetworkManager and BlueZ are read over the system bus.
    pub(crate) fn uses_bus(&self) -> bool {
        self.bus
    }
    pub(crate) fn sysfs(&self) -> &Path {
        &self.sysfs
    }
    pub fn from_environment() -> Self {
        Self {
            tools: std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                .filter(|p| p.is_absolute())
                .collect(),
            sysfs: PathBuf::from("/sys"),
            allow_power: std::env::var("ENZUI_ALLOW_SYSTEM_POWER").as_deref() == Ok("1"),
            bus: true,
            login_compositor: std::env::var("XDG_SESSION_ID")
                .ok()
                .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric()))
                .and_then(|_| crate::compositor::Compositor::from_environment().ok()),
        }
    }
    /// Tools and sysfs from `root` only, and no bus: for tests.
    #[cfg(test)]
    pub(crate) fn fixture(root: &Path) -> Self {
        Self {
            tools: vec![root.into()],
            sysfs: root.into(),
            allow_power: false,
            bus: false,
            login_compositor: None,
        }
    }
    pub(crate) fn tool(&self, name: &str) -> Option<PathBuf> {
        self.tools.iter().map(|dir| dir.join(name)).find(|p| {
            p.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
    }
    /// Sets the level of an app's playback streams. WirePlumber remembers it
    /// for the app's later streams.
    pub async fn set_stream_volume(&self, nodes: &[u64], percent: u8) -> Result<(), String> {
        let level = format!("{}%", percent.min(100));
        for node in nodes {
            self.run("wpctl", &["set-volume", &node.to_string(), &level])
                .await?;
        }
        Ok(())
    }
    /// Mutes or unmutes an app's playback streams.
    pub async fn set_stream_mute(&self, nodes: &[u64], muted: bool) -> Result<(), String> {
        let value = if muted { "1" } else { "0" };
        for node in nodes {
            self.run("wpctl", &["set-mute", &node.to_string(), value])
                .await?;
        }
        Ok(())
    }
    /// Starts or stops a hands-free voice typing take.
    pub async fn toggle_dictation(&self) -> Result<String, String> {
        self.run("enzimos-dictation", &["toggle"]).await
    }
    pub(crate) async fn run(&self, name: &str, args: &[&str]) -> Result<String, String> {
        self.run_with(name, args, None, Duration::from_secs(3))
            .await
            .map_err(|failure| match failure {
                Failure::Rejected(_) => tr!("shell-rejected-the-request-check-device-permissions", "arg0" => name.to_owned()),
                Failure::Other(message) => message,
            })
    }
    // Runs a bounded tool with optional stdin for secrets; reports its last error line on
    // refusal.
    pub(crate) async fn run_with(
        &self,
        name: &str,
        args: &[&str],
        input: Option<&str>,
        limit: Duration,
    ) -> Result<String, Failure> {
        let executable = self.tool(name).ok_or_else(|| {
            Failure::Other(tr!("shell-is-not-installed", "arg0" => name.to_owned()))
        })?;
        let result = tokio::time::timeout(limit, async {
            let mut child = Command::new(executable)
                .args(args)
                .env("LC_ALL", "C")
                .env("NO_COLOR", "1")
                .stdin(if input.is_some() {
                    Stdio::piped()
                } else {
                    Stdio::null()
                })
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .map_err(|_| {
                    Failure::Other(tr!("shell-could-not-start", "arg0" => name.to_owned()))
                })?;
            if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
                use tokio::io::AsyncWriteExt;
                stdin
                    .write_all(input.as_bytes())
                    .await
                    .map_err(|_| Failure::Other(tr("shell-could-not-send-the-request").into()))?;
            }
            let bound = if matches!(name, "pw-dump" | "nmcli") {
                1024 * 1024
            } else {
                65536
            };
            let mut bytes = Vec::new();
            let mut errors = Vec::new();
            let mut stdout = child
                .stdout
                .take()
                .ok_or_else(|| Failure::Other(tr("shell-missing-command-output").into()))?
                .take(bound + 1);
            let mut stderr = child
                .stderr
                .take()
                .ok_or_else(|| Failure::Other(tr("shell-missing-command-output").into()))?
                .take(4096);
            let (out, _) = tokio::join!(
                stdout.read_to_end(&mut bytes),
                stderr.read_to_end(&mut errors)
            );
            out.map_err(|_| Failure::Other(tr("shell-could-not-read-control-response").into()))?;
            if bytes.len() as u64 > bound {
                return Err(Failure::Other(
                    tr("shell-control-response-exceeded-its-bound").into(),
                ));
            }
            if !child
                .wait()
                .await
                .map_err(|_| {
                    Failure::Other(tr("shell-could-not-wait-for-control-response").into())
                })?
                .success()
            {
                let text = String::from_utf8_lossy(&errors);
                // nmcli ends with a journalctl hint naming the connection's
                // UUID and device; the error itself is the line before it.
                let line = text
                    .lines()
                    .rev()
                    .map(str::trim)
                    .find(|l| !l.is_empty() && !l.starts_with("Hint:"))
                    .unwrap_or("");
                return Err(Failure::Rejected(line.chars().take(200).collect()));
            }
            String::from_utf8(bytes)
                .map_err(|_| Failure::Other(tr("shell-invalid-control-response").into()))
        })
        .await;
        result.unwrap_or_else(|_| {
            Err(Failure::Other(
                tr!("shell-did-not-respond", "arg0" => name.to_owned()),
            ))
        })
    }
    /// PulseAudio without PipeWire's tools: `pactl` reads and sets the
    /// levels and the default devices.
    pub(crate) fn pulse_only(&self) -> bool {
        self.tool("wpctl").is_none() && self.tool("pactl").is_some()
    }
    async fn pulse_level(&self, kind: crate::audio_devices::Kind) -> Result<Audio, String> {
        let (volume_verb, mute_verb) = (
            format!("get-{}-volume", kind.pulse_noun()),
            format!("get-{}-mute", kind.pulse_noun()),
        );
        let volume_args = [volume_verb.as_str(), kind.pulse_default()];
        let mute_args = [mute_verb.as_str(), kind.pulse_default()];
        let (volume, mute) = tokio::join!(
            self.run("pactl", &volume_args),
            self.run("pactl", &mute_args),
        );
        let (percent, muted) = crate::audio_devices::pulse_level(&volume?, &mute?)
            .ok_or_else(|| tr("shell-invalid-audio-device-response").to_owned())?;
        Ok(Audio { percent, muted })
    }
    async fn pulse_devices(&self) -> Result<crate::audio_devices::Devices, String> {
        use crate::audio_devices::{self, Kind};
        let (sink_args, source_args) = (
            ["--format=json", "list", "sinks"],
            ["--format=json", "list", "sources"],
        );
        let (sinks, sources, sink, source) = tokio::join!(
            self.run("pactl", &sink_args),
            self.run("pactl", &source_args),
            self.run("pactl", &["get-default-sink"]),
            self.run("pactl", &["get-default-source"]),
        );
        let nodes = audio_devices::parse_pulse(&sinks?, &sources?)?;
        let default = |kind: Kind, name: Result<String, String>| {
            let name = name.ok()?;
            nodes
                .iter()
                .find(|d| d.kind == kind && d.name == name.trim())
                .map(|d| d.serial)
        };
        let (output, input) = (default(Kind::Output, sink), default(Kind::Input, source));
        Ok(audio_devices::Devices {
            nodes,
            output,
            input,
        })
    }
    async fn pulse_set_default(&self, device: &crate::audio_devices::Device) -> Result<(), String> {
        let current = self.pulse_devices().await?;
        if !current
            .nodes
            .iter()
            .any(|d| d.kind == device.kind && d.id == device.id && d.name == device.name)
        {
            return Err(tr("shell-audio-device-changed-refresh-the-device-list").into());
        }
        let verb = format!("set-default-{}", device.kind.pulse_noun());
        self.run("pactl", &[&verb, &device.name]).await?;
        let verb = format!("get-default-{}", device.kind.pulse_noun());
        if self.run("pactl", &[&verb]).await?.trim() != device.name {
            return Err(tr("shell-audio-device-did-not-become-the-default").into());
        }
        Ok(())
    }
    pub async fn audio_devices(&self) -> Result<crate::audio_devices::Devices, String> {
        use crate::audio_devices::{self, Kind};
        if self.pulse_only() {
            return self.pulse_devices().await;
        }
        let output_args = ["inspect", Kind::Output.default_target()];
        let input_args = ["inspect", Kind::Input.default_target()];
        let (dump, output, input) = tokio::join!(
            self.run("pw-dump", &[]),
            self.run("wpctl", &output_args),
            self.run("wpctl", &input_args),
        );
        Ok(audio_devices::Devices {
            nodes: audio_devices::parse_dump(&dump?)?,
            output: output.ok().and_then(|text| audio_devices::serial(&text)),
            input: input.ok().and_then(|text| audio_devices::serial(&text)),
        })
    }
    pub(crate) async fn output_audio(&self) -> Option<Audio> {
        self.audio_level(crate::audio_devices::Kind::Output).await
    }
    /// The device sound goes to now, and its level.
    pub async fn output_device(&self) -> Option<(crate::audio_devices::Device, Audio)> {
        let (devices, audio) = tokio::join!(self.audio_devices(), self.output_audio());
        let devices = devices.ok()?;
        let serial = devices.output?;
        let device = devices.nodes.into_iter().find(|d| d.serial == serial)?;
        Some((device, audio?))
    }
    async fn audio_level(&self, kind: crate::audio_devices::Kind) -> Option<Audio> {
        if self.pulse_only() {
            self.pulse_level(kind).await.ok()
        } else {
            parse_audio(
                &self
                    .run("wpctl", &["get-volume", kind.default_target()])
                    .await
                    .ok()?,
            )
        }
    }
    pub async fn snapshot(&self) -> SystemSnapshot {
        self.snapshot_with(true, true).await
    }
    /// The system's state; without `network` or `audio`, those are left at
    /// their defaults for a caller that follows NetworkManager's signals or
    /// PipeWire's changes instead.
    pub async fn snapshot_with(&self, network: bool, audio: bool) -> SystemSnapshot {
        let read_network = network;
        let volume = |kind| async move {
            if audio {
                self.audio_level(kind).await
            } else {
                None
            }
        };
        let bluetooth = async {
            let Ok(mut entries) = tokio::fs::read_dir(self.sysfs.join("class/bluetooth")).await
            else {
                return (None, false, Vec::new());
            };
            if entries.next_entry().await.ok().flatten().is_none() {
                return (None, false, Vec::new());
            }
            if self.bus
                && let Some((powered, devices)) =
                    crate::bus::bounded(bluetooth_state()).await.flatten()
            {
                return (Some(powered), false, devices);
            }
            match self
                .run("bluetoothctl", &["--timeout", "1", "show"])
                .await
                .ok()
                .and_then(|s| parse_bluetooth(&s))
            {
                Some(powered) => (Some(powered), false, Vec::new()),
                None => (None, true, Vec::new()),
            }
        };
        // Prefer the bus to avoid spawning a process per read.
        let network = async {
            if !read_network {
                return (Network::default(), false);
            }
            if self.bus
                && let Some(system) = crate::bus::system().await
                && let Some(devices) = crate::network_connectivity::devices(&system).await
            {
                return (Network::from(devices), false);
            }
            let (devices, radio) = tokio::join!(
                self.run("nmcli", &["-t", "-f", "TYPE,STATE", "device", "status"]),
                self.run("nmcli", &["-t", "-f", "WIFI", "radio"]),
            );
            let Ok(devices) = devices else {
                return (Network::default(), true);
            };
            let mut network = parse_network(&devices);
            network.wifi_enabled = radio.ok().and_then(|v| match v.trim() {
                "enabled" => Some(true),
                "disabled" => Some(false),
                _ => None,
            });
            (network, false)
        };
        let (
            audio,
            microphone,
            (mut network, nm_failed),
            (bluetooth, bluetooth_service_unavailable, bluetooth_devices),
        ) = tokio::join!(
            volume(crate::audio_devices::Kind::Output),
            volume(crate::audio_devices::Kind::Input),
            network,
            bluetooth
        );
        let platform = async {
            if self.bus {
                Some(crate::platform::current().await)
            } else {
                None
            }
        };
        let (power_mode, drives, game_mode, platform) = tokio::join!(
            crate::power_mode::read(),
            async {
                crate::bus::bounded(crate::drives::mounted())
                    .await
                    .flatten()
            },
            crate::game_mode::read(),
            platform
        );
        if nm_failed {
            let nm_expected = platform
                .as_ref()
                .is_some_and(crate::platform::Platform::is_enzimos)
                || (self.tool("nmcli").is_some()
                    && platform
                        .as_ref()
                        .is_none_or(|p| p.network_services.is_empty()));
            if nm_expected {
                network.service_unavailable = true;
            }
        }
        let phone = tokio::time::timeout(Duration::from_millis(300), crate::phone_link::presence())
            .await
            .ok()
            .flatten();
        let (battery, battery_warning_level) = match if self.bus && self.allow_power {
            crate::bus::bounded(crate::battery_warnings::reading())
                .await
                .flatten()
        } else {
            None
        } {
            Some((battery, level)) => (Some(battery), Some(level)),
            None => (self.battery().await, None),
        };
        SystemSnapshot {
            phone,
            platform,
            power_mode,
            drives,
            game_mode,
            system_writes: self.allow_power
                || crate::desktop_session::mode() == crate::desktop_session::Mode::Installed,
            audio,
            microphone,
            network,
            bluetooth,
            bluetooth_service_unavailable,
            bluetooth_devices,
            brightness: self.brightness().await,
            battery,
            battery_warning_level,
            screenshot: self.tool("grim").is_some(),
            dictation: self.tool("enzimos-dictation").is_some(),
            lock: crate::session_lock::managed()
                || crate::session_lock::command().is_some()
                || self.tool("swaylock").is_some(),
            power: self.allow_power && self.tool("systemctl").is_some(),
        }
    }
    pub(crate) async fn brightness(&self) -> Option<Brightness> {
        let mut entries = tokio::fs::read_dir(self.sysfs.join("class/backlight"))
            .await
            .ok()?;
        for _ in 0..16 {
            let Some(entry) = entries.next_entry().await.ok()? else {
                break;
            };
            let device = entry.file_name().to_str()?.to_owned();
            if !device_name(&device) {
                continue;
            }
            let current = number(&entry.path().join("brightness")).await;
            let maximum = number(&entry.path().join("max_brightness")).await;
            if let (Some(current), Some(maximum)) = (current, maximum)
                && maximum > 0
                && current <= maximum
            {
                return Some(Brightness {
                    device,
                    percent: ((current as f64 / maximum as f64) * 100.0).round() as u8,
                });
            }
        }
        None
    }
    pub(crate) async fn battery(&self) -> Option<Battery> {
        let mut entries = tokio::fs::read_dir(self.sysfs.join("class/power_supply"))
            .await
            .ok()?;
        let mut battery = None;
        let mut adapters_online = Vec::new();
        for _ in 0..32 {
            let Some(entry) = entries.next_entry().await.ok()? else {
                break;
            };
            let p = entry.path();
            if small_text(&p.join("scope")).await.as_deref().map(str::trim) == Some("Device") {
                continue;
            }
            match small_text(&p.join("type")).await.as_deref().map(str::trim) {
                Some(kind) if kind == "Mains" || kind.starts_with("USB") => {
                    if let Some(online) = number(&p.join("online")).await {
                        adapters_online.push(online > 0);
                    }
                }
                Some("Battery") if battery.is_none() => {
                    // An empty battery bay keeps its supply entry and reads as 0%.
                    if small_text(&p.join("present"))
                        .await
                        .as_deref()
                        .map(str::trim)
                        == Some("0")
                    {
                        continue;
                    }
                    if let Some(percent) = number(&p.join("capacity")).await.filter(|v| *v <= 100) {
                        let status = small_text(&p.join("status")).await;
                        battery = Some((percent as u8, status.map(|s| s.trim().to_owned())));
                    }
                }
                _ => {}
            }
        }
        let (percent, status) = battery?;
        Some(Battery {
            percent,
            charging: status.as_deref() == Some("Charging"),
            external_power: external_power(&adapters_online, status.as_deref()),
            estimate: crate::battery_estimate::Estimate::None,
        })
    }
    /// The current default output, named so that a later change of default does not redirect it.
    async fn default_output(&self) -> Result<String, String> {
        use crate::audio_devices::Kind;
        let output = if self.pulse_only() {
            let name = self.run("pactl", &["get-default-sink"]).await?;
            Some(name.trim().to_owned()).filter(|name| !name.is_empty() && !name.starts_with('-'))
        } else {
            let inspection = self
                .run("wpctl", &["inspect", Kind::Output.default_target()])
                .await?;
            inspection
                .strip_prefix("id ")
                .and_then(|rest| rest.split(',').next())
                .filter(|id| id.parse::<u32>().is_ok())
                .map(str::to_owned)
        };
        output.ok_or_else(|| tr("shell-audio-device-changed-refresh-the-device-list").into())
    }
    pub async fn apply(&self, action: &Action) -> Result<(), String> {
        use crate::audio_devices::Kind;
        let pulse = |verb: &str, kind: Kind, value: String| {
            let verb = format!("set-{}-{verb}", kind.pulse_noun());
            async move {
                self.run("pactl", &[&verb, kind.pulse_default(), &value])
                    .await
                    .map(drop)
            }
        };
        let (tool, volume_verb, mute_verb, default_output) = if self.pulse_only() {
            ("pactl", "set-sink-volume", "set-sink-mute", Kind::Output.pulse_default())
        } else {
            ("wpctl", "set-volume", "set-mute", Kind::Output.default_target())
        };
        match action {
            Action::Volume(value, unmute) if *value <= 100 => {
                // The default can change between the two commands.
                let output = if *unmute {
                    self.default_output().await?
                } else {
                    default_output.to_owned()
                };
                let level = format!("{value}%");
                let mut args = vec![volume_verb];
                if tool == "wpctl" {
                    args.extend(["--limit", "1.0"]);
                }
                args.extend([output.as_str(), level.as_str()]);
                self.run(tool, &args).await?;
                if *unmute {
                    self.run(tool, &[mute_verb, &output, "0"]).await?;
                }
            }
            Action::Mute(value) => {
                let value = if *value { "1" } else { "0" };
                self.run(tool, &[mute_verb, default_output, value]).await?;
            }
            Action::MicrophoneMute(value) if self.pulse_only() => {
                pulse("mute", Kind::Input, u8::from(*value).to_string()).await?;
            }
            Action::AudioDevice(device) if self.pulse_only() => {
                self.pulse_set_default(device).await?;
            }
            Action::MicrophoneMute(value) => {
                self.run(
                    "wpctl",
                    &[
                        "set-mute",
                        "@DEFAULT_AUDIO_SOURCE@",
                        if *value { "1" } else { "0" },
                    ],
                )
                .await?;
            }
            Action::AudioDevice(device) => {
                let id = device.id.to_string();
                let current = self.run("wpctl", &["inspect", &id]).await?;
                if !crate::audio_devices::matches(device, &current) {
                    return Err(tr("shell-audio-device-changed-refresh-the-device-list").into());
                }
                if let Err(error) = self.run("wpctl", &["set-default", &id]).await {
                    // Older wpctl rejects virtual sources that the Pulse bridge can select.
                    if crate::audio_devices::property(&current, "media.class")
                        != Some("Audio/Source/Virtual")
                        || self.tool("pactl").is_none()
                        || device.name.starts_with('-')
                    {
                        return Err(error);
                    }
                    self.run("pactl", &["set-default-source", &device.name])
                        .await?;
                }
                let selected = self
                    .run("wpctl", &["inspect", device.kind.default_target()])
                    .await?;
                if !crate::audio_devices::matches(device, &selected) {
                    return Err(tr("shell-audio-device-did-not-become-the-default").into());
                }
            }
            Action::Brightness(value) if (5..=100).contains(value) => {
                let device = self
                    .brightness()
                    .await
                    .ok_or_else(|| tr("shell-no-controllable-backlight-is-available"))?
                    .device;
                if self.tool("brightnessctl").is_some() {
                    self.run(
                        "brightnessctl",
                        &["--device", &device, "set", &format!("{value}%")],
                    )
                    .await?;
                } else if self.allow_power && self.sysfs == Path::new("/sys") {
                    let maximum = number(
                        &self
                            .sysfs
                            .join("class/backlight")
                            .join(&device)
                            .join("max_brightness"),
                    )
                    .await
                    .ok_or_else(|| tr("shell-no-controllable-backlight-is-available"))?;
                    let maximum = u32::try_from(maximum)
                        .map_err(|_| tr("shell-no-controllable-backlight-is-available"))?;
                    let raw = ((u64::from(maximum) * u64::from(*value) + 50) / 100).max(1);
                    crate::session_activity::set_brightness(
                        &device,
                        u32::try_from(raw)
                            .map_err(|_| tr("shell-no-controllable-backlight-is-available"))?,
                    )
                    .await?;
                } else {
                    return Err(tr("shell-no-controllable-backlight-is-available").into());
                }
            }
            Action::Wifi(value) => {
                let snapshot = self.snapshot().await;
                if snapshot.network.service_unavailable {
                    return Err(tr("shell-network-service-not-running").into());
                }
                if !snapshot.network.wifi_present || snapshot.network.wifi_enabled.is_none() {
                    return Err(tr("shell-no-wi-fi-radio-is-available").into());
                }
                self.run(
                    "nmcli",
                    &["radio", "wifi", if *value { "on" } else { "off" }],
                )
                .await?;
            }
            Action::Bluetooth(value) => {
                if self.snapshot().await.bluetooth_service_unavailable {
                    return Err(tr("shell-bluetooth-service-not-running").into());
                }
                self.run(
                    "bluetoothctl",
                    &["power", if *value { "on" } else { "off" }],
                )
                .await?;
                if parse_bluetooth(&self.run("bluetoothctl", &["show"]).await?) != Some(*value) {
                    return Err(tr("shell-bluetooth-did-not-reach-the-requested-state").into());
                }
            }
            Action::Lock
                if crate::session_lock::managed() || crate::session_lock::command().is_some() =>
            {
                // A caller timeout does not cancel the shared acquisition.
                // Never race another client against a native lock.
                crate::session_lock::lock().await?;
            }
            Action::Lock => {
                static FALLBACK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
                let _guard = FALLBACK
                    .try_lock()
                    .map_err(|_| tr("shell-the-lock-screen-is-still-starting"))?;
                if crate::session_lock::locking() {
                    return Err(tr("shell-the-lock-screen-is-still-starting").into());
                }
                self.run("swaylock", &["--daemonize", "--color", "202124"])
                    .await?;
            }
            Action::PowerMode(_) | Action::Mount(_) | Action::Eject(_)
                if !(self.allow_power
                    || crate::desktop_session::mode()
                        == crate::desktop_session::Mode::Installed) =>
            {
                return Err(tr("shell-this-preview-does-not-change-your-computer").into());
            }
            Action::PowerMode(profile) => crate::power_mode::set(*profile).await?,
            Action::GameMode(enabled)
                if self.allow_power
                    || crate::desktop_session::mode()
                        == crate::desktop_session::Mode::Installed =>
            {
                crate::game_mode::set(*enabled).await?;
            }
            Action::GameMode(_) => {
                return Err(tr("shell-game-mode-changes-are-off-in-this-preview").into());
            }
            Action::Mount(drive) => {
                crate::drives::mount_drive(drive).await?;
            }
            Action::Eject(drive) => crate::drives::eject_mounted(drive).await?,
            Action::Suspend if self.allow_power => {
                let suspend = async {
                    crate::power_policy::prepare_request().await?;
                    self.run("systemctl", &["suspend"]).await
                };
                if let Err(error) = suspend.await {
                    tokio::spawn(crate::session_lock::lock());
                    return Err(error);
                }
            }
            Action::Suspend => {
                return Err(
                    tr("shell-system-power-actions-are-disabled-in-this-nested-preview").into(),
                );
            }
            Action::PowerOff | Action::Restart if self.allow_power => {
                self.run(
                    "systemctl",
                    &[
                        if *action == Action::PowerOff {
                            "poweroff"
                        } else {
                            "reboot"
                        },
                        "--no-wall",
                    ],
                )
                .await?;
            }
            Action::PowerOffAnyway | Action::RestartAnyway if self.allow_power => {
                let verb = if *action == Action::PowerOffAnyway {
                    "poweroff"
                } else {
                    "reboot"
                };
                self.run("systemctl", &[verb, "--check-inhibitors=no", "--no-wall"])
                    .await?;
            }
            Action::PowerOff | Action::Restart | Action::PowerOffAnyway | Action::RestartAnyway => {
                return Err(
                    tr("shell-system-power-actions-are-disabled-in-this-nested-preview").into(),
                );
            }
            Action::LogOut if self.allow_power => {
                let compositor = self
                    .login_compositor
                    .as_ref()
                    .ok_or_else(|| tr("shell-this-desktop-is-not-running-in-a-login-session"))?;
                // Let the session command return to its display manager. Killing
                // the login scope also kills SDDM's PAM helper before it can close.
                crate::desktop_portal::portal_inhibit::logout(true).await;
                if let Err(error) = compositor.request(&["dispatch", "hl.dsp.exit()"]).await {
                    crate::desktop_portal::portal_inhibit::logout(false).await;
                    return Err(error);
                }
            }
            Action::LogOut => {
                return Err(
                    tr("shell-system-power-actions-are-disabled-in-this-nested-preview").into(),
                );
            }
            _ => {
                return Err(tr("shell-control-value-is-outside-its-allowed-range").into());
            }
        }
        Ok(())
    }
    pub async fn screenshot(&self, output: &str, directory: &Path) -> Result<PathBuf, String> {
        if output.is_empty()
            || output.len() > 180
            || output.starts_with("ENZREMOTE-")
            || output.chars().any(char::is_control)
        {
            return Err(tr("shell-invalid-desktop-capture-output").into());
        }
        let tool = self
            .tool("grim")
            .ok_or_else(|| tr("shell-grim-is-not-installed"))?;
        if !directory.is_absolute() {
            return Err(tr("shell-screenshot-directory-must-be-absolute").into());
        }
        tokio::fs::create_dir_all(directory)
            .await
            .map_err(|_| tr("shell-cannot-create-screenshot-directory"))?;
        let path = directory.join(format!(
            "Screenshot-{}-{}.png",
            chrono::Local::now().format("%Y%m%d-%H%M%S-%f"),
            std::process::id()
        ));
        let file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)
            .map_err(|_| tr("shell-cannot-create-screenshot-file"))?;
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            Command::new(tool)
                .args(["-o", output, "-"])
                .stdin(Stdio::null())
                .stdout(Stdio::from(file))
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .status(),
        )
        .await;
        if !matches!(result, Ok(Ok(status)) if status.success()) {
            let _ = tokio::fs::remove_file(&path).await;
            return Err(
                tr("shell-screenshot-failed-or-timed-out-no-other-output-was-captured").into(),
            );
        }
        Ok(path)
    }
}

async fn small_text(path: &Path) -> Option<String> {
    let file = tokio::fs::File::open(path).await.ok()?;
    let mut text = String::new();
    file.take(4097).read_to_string(&mut text).await.ok()?;
    (text.len() <= 4096).then_some(text)
}
async fn number(path: &Path) -> Option<u64> {
    small_text(path).await?.trim().parse().ok()
}
// An online adapter means external power. Without a readable adapter, any
// battery state but discharging does, such as Full or a charge limit's Not charging.
fn external_power(adapters_online: &[bool], status: Option<&str>) -> bool {
    adapters_online.contains(&true)
        || match status {
            Some("Charging") => true,
            Some("Discharging") => false,
            _ => adapters_online.is_empty(),
        }
}
/// Whether `sysfs` lists a backlight that brightness changes can reach.
pub fn backlight_present(sysfs: &Path) -> bool {
    std::fs::read_dir(sysfs.join("class/backlight")).is_ok_and(|entries| {
        entries
            .take(16)
            .flatten()
            .any(|entry| entry.file_name().to_str().is_some_and(device_name))
    })
}
fn device_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}
fn parse_audio(text: &str) -> Option<Audio> {
    let value: f32 = text
        .strip_prefix("Volume:")?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    if !value.is_finite() || !(0.0..=2.0).contains(&value) {
        return None;
    }
    Some(Audio {
        percent: (value * 100.0).round().clamp(0.0, 100.0) as u8,
        muted: text.contains("[MUTED]"),
    })
}
impl From<crate::network_connectivity::Devices> for Network {
    fn from(devices: crate::network_connectivity::Devices) -> Self {
        Self {
            ethernet: devices.ethernet,
            ethernet_present: devices.ethernet_present,
            wifi_present: devices.wifi_present,
            wifi_connected: devices.wifi_connected,
            wifi_enabled: devices.wifi_enabled,
            connecting: devices.connecting,
            wifi_name: devices.wifi_name,
            hotspot: devices.hotspot,
            service_unavailable: false,
            connectivity: crate::network_connectivity::State::default(),
        }
    }
}

fn parse_network(text: &str) -> Network {
    let mut result = Network::default();
    for line in text.lines() {
        if let Some((kind, state)) = line.split_once(':') {
            let connected = state == "connected" || state == "connected (externally)";
            if kind == "ethernet" {
                result.ethernet_present = true;
                result.ethernet |= connected;
            }
            if kind == "wifi" {
                result.wifi_present = true;
                result.wifi_connected |= connected;
            }
        }
    }
    result
}
/// Whether BlueZ's first adapter is powered and the names of the connected
/// devices, read over the system bus; `None` when BlueZ does not answer there.
async fn bluetooth_state() -> Option<(bool, Vec<String>)> {
    let system = crate::bus::system().await?;
    let objects = zbus::fdo::ObjectManagerProxy::builder(&system)
        .destination("org.bluez")
        .ok()?
        .path("/")
        .ok()?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
        .ok()?;
    let managed = tokio::time::timeout(Duration::from_secs(1), objects.get_managed_objects())
        .await
        .ok()?
        .ok()?;
    let (_, properties) = first_adapter(&managed)?;
    let powered = bool::try_from(properties.get("Powered")?).ok()?;
    let mut devices: Vec<String> = managed
        .values()
        .filter_map(|interfaces| {
            let (_, props) = interfaces
                .iter()
                .find(|(name, _)| name.as_str() == "org.bluez.Device1")?;
            (bool::try_from(props.get("Connected")?).ok() == Some(true)).then_some(())?;
            crate::network_connectivity::shown_name(<&str>::try_from(props.get("Alias")?).ok()?)
        })
        .collect();
    devices.sort();
    Some((powered, devices))
}

pub(crate) fn first_adapter(
    managed: &zbus::fdo::ManagedObjects,
) -> Option<(&str, &std::collections::HashMap<String, zbus::zvariant::OwnedValue>)> {
    managed
        .iter()
        .filter_map(|(path, interfaces)| {
            let (_, props) = interfaces
                .iter()
                .find(|(name, _)| name.as_str() == "org.bluez.Adapter1")?;
            Some((path.as_str(), props))
        })
        .min_by_key(|(path, _)| *path)
}

fn parse_bluetooth(text: &str) -> Option<bool> {
    text.lines().find_map(|line| match line.trim() {
        "Powered: yes" => Some(true),
        "Powered: no" => Some(false),
        _ => None,
    })
}

pub fn screenshot_directory() -> Option<PathBuf> {
    std::env::var_os("ENZUI_SCREENSHOT_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join("Pictures/Screenshots")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bluetooth_power_uses_the_same_adapter_as_settings() {
        let mut managed = zbus::fdo::ManagedObjects::new();
        for (path, powered) in [("/org/bluez/hci1", true), ("/org/bluez/hci0", false)] {
            managed.insert(
                path.try_into().unwrap(),
                [(
                    zbus::names::OwnedInterfaceName::try_from("org.bluez.Adapter1").unwrap(),
                    [("Powered".into(), powered.into())].into(),
                )]
                .into(),
            );
        }
        let (path, props) = first_adapter(&managed).unwrap();
        assert_eq!(path, "/org/bluez/hci0");
        assert!(!bool::try_from(&props["Powered"]).unwrap());
    }
}
