//! Read-mostly system settings with missing tools reported as unavailable.
//! Host mutations beyond audio require explicit permission through writes_allowed.

use enzimos_shell::i18n::tr;
const VPN_LOCK: &str = "enzimos-vpn-lock.service";

mod actions;
pub mod backup_drives;
pub mod backup_recovery;
pub mod backup_remote;
pub mod backup_setup;
pub mod backups;
mod demo;
pub mod display;
pub mod enzimos;
pub mod live_updates;
pub mod files_shares;
pub mod hotspot;
mod ipv6;
mod nm_bus;
pub mod pairing;
mod parse;
pub mod phone_network;
mod read;
mod types;
mod wired_security;
#[cfg(test)]
mod wired_ipv6_tests;

pub use actions::printer_queue_name;
pub use parse::{valid_vpn_username, xkb_layouts};
pub use ipv6::{Ipv6, Ipv6Field, Ipv6Method, split_list};
pub use types::*;
pub use wired_security::{Eap, Field as WiredField, InnerAuth, Wired8021x};

use crate::system_controls::SystemControls;
#[derive(Clone, Debug, PartialEq)]
pub enum Reading {
    Display(display::Displays),
    Network(Network),
    Bluetooth(Bluetooth),
    Sound(Sound),
    Power(Power),
    Printers(Printers),
    DateTime(Clock),
    About(Box<About>),
    Updates(Backed<enzimos::SystemState>),
    Safety(Backed<Box<enzimos::Safety>>),
    Agents(Agents),
    Apps(Apps),
}

impl Reading {
    fn apply_display(d: &mut display::Displays, layout: &[display::Change]) {
        for change in layout {
            for output in d.outputs.iter_mut().filter(|o| o.name == change.output) {
                output.current = output
                    .modes
                    .iter()
                    .position(|m| *m == change.mode)
                    .or(output.current);
                output.scale = change.scale;
                output.rotation = change.rotation;
                output.position = change.position;
                output.enabled = change.enabled;
            }
        }
    }

    /// Preserve the last valid reading when a busy backend refuses refresh.
    #[must_use]
    pub fn refused_over(&self, previous: &Reading) -> bool {
        match (self, previous) {
            (Reading::Updates(Backed::Refused(_)), Reading::Updates(Backed::Ready(state))) => {
                state.rolling_update == Some(enzimos::RollingUpdate::InProgress)
            }
            (Reading::Safety(Backed::Refused(_)), Reading::Safety(Backed::Ready(_))) => true,
            _ => false,
        }
    }
}

const MICROPHONE_CLEANUP_UNIT: &str = "enzimos-microphone-cleanup.service";

#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Display(Vec<display::Change>),
    RestoreDisplay(Vec<display::Change>),
    OutputVolume(u8),
    PlaybackVolume {
        index: u32,
        client: u32,
        percent: u8,
    },
    OutputMute(bool),
    InputVolume(u8),
    InputMute(bool),
    MicrophoneCleanup(bool),
    AudioDevice(crate::audio_devices::Device),
    WifiRadio(bool),
    Proxy(crate::network_proxy::Configuration),
    HotspotStart {
        ssid: String,
        password: Secret,
    },
    HotspotStop(String),
    Vpn(String, bool),
    VpnLock(bool),
    VpnRemove(String),
    VpnRouteAll {
        uuid: String,
        all: bool,
    },
    VpnMetered {
        uuid: String,
        metered: bool,
    },
    VpnUsername {
        uuid: String,
        name: String,
    },
    ConnectivityCheck,
    ConnectivityChecks(bool),
    /// Opens the captive portal's sign-in page (the configured probe URL).
    PortalSignIn,
    WifiJoin {
        ssid: String,
        password: Option<Secret>,
        hidden: bool,
        enterprise: Option<Enterprise>,
        /// WPA3 Personal (SAE). A hidden network's security cannot be read
        /// from a scan, so the user chooses it.
        wpa3: bool,
        /// The listed network's security; `None` for a hidden one.
        security: Option<WifiSecurity>,
    },
    /// Forgets the saved profiles of the Wi-Fi network with this SSID and security.
    Forget(String, WifiSecurity),
    WifiDisconnect,
    Airplane(bool),
    Trust {
        connection: String,
        trusted: bool,
    },
    Dns {
        connection: String,
        servers: Vec<String>,
    },
    Ipv4 {
        connection: String,
        manual: Option<ManualIpv4>,
    },
    /// The IPv6 method and, for manual addressing, the addresses, gateway
    /// and DNS servers of a Wi-Fi or wired connection.
    Ipv6 {
        connection: String,
        config: Ipv6,
    },
    /// Turns 802.1X sign-in on a wired link on (`Some`) or off. `connection`
    /// is the link's profile UUID, empty when it has none yet; `secret` is
    /// the password, or the TLS key's, and `None` keeps the stored one.
    Wired8021x {
        device: String,
        connection: String,
        security: Option<Wired8021x>,
        secret: Option<Secret>,
    },
    /// Switches a connected Bluetooth audio device between music quality
    /// and the headset profile with a microphone.
    BluetoothAudioProfile {
        address: String,
        profile: crate::bluetooth_audio::Profile,
    },
    /// Marks a Wi-Fi or wired connection as data-capped, or with `None` leaves
    /// that to NetworkManager's detection.
    Metered {
        connection: String,
        metered: Option<bool>,
    },
    VpnImport(String),
    /// A VPN added by hand from the Settings form.
    VpnAdd(Box<crate::vpn_manual::Spec>),
    Firewall(bool),
    Bluetooth(bool),
    BluetoothDevice(String, bool),
    BluetoothSearch,
    BluetoothPair(String),
    BluetoothRemove(String),
    PowerProfile(String),
    GameModeOption(crate::game_mode::preferences::OptionKey, u8),
    DefaultPrinter(String),
    PrinterAdd(Discovered),
    PrinterRemove(String),
    PrinterTest(String),
    /// Pauses (`true`) or resumes a queue, through cups-pk-helper.
    PrinterPause(String, bool),
    /// Cancels one of this account's own jobs (`queue-id`).
    JobCancel(String),
    Ntp(bool),
    /// Sets the clock to a local date and time while network time is off.
    SetTime(chrono::NaiveDateTime),
    Timezone(String),
    Hostname(String),
    HomeHistory(bool),
    BackupSchedule(bool),
    /// enzimOS: the critical battery action from the next boot.
    /// `risk_acknowledged` only from the user's own confirmation.
    CriticalBattery {
        action: String,
        risk_acknowledged: bool,
    },
    MemoryPolicy {
        mode: String,
        risk_acknowledged: bool,
    },
    TemporaryStorage(String),
    AgentRevokeIdentity(String),
    AgentRevokePermission {
        agent: String,
        app: String,
        function: String,
    },
    AgentAppGrant {
        agent: String,
        app: String,
        grant: Option<crate::agent_center::AppGrant>,
    },
    AgentClearActivity,
    DefaultApp {
        kind: crate::default_apps::Kind,
        id: String,
    },
    StartupApp {
        id: String,
        review: crate::startup_apps::Review,
        enabled: bool,
        adding: bool,
    },
    AppPermission {
        app: String,
        kind: crate::app_permissions::Kind,
        allowed: bool,
    },
    /// Forgets a screen-sharing grant by its id.
    ScreenSharingRevoke(String),
}

/// enzimOS changes that can run for minutes; they run beside the request
/// queue so other settings stay usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LongJob {
    BackupNow,
    InstallUpdates,
    RetryRecovery,
    RecoverUpdate,
}

/// Progress reported by system plan and submit calls.
#[derive(Clone, Copy, Debug)]
pub enum UpdateJobPhase {
    AwaitingApproval,
    Installing,
}

impl Request {
    /// Requests that start long tool runs; the UI shows them as progress.
    pub fn slow(&self) -> bool {
        matches!(
            self,
            Self::WifiJoin { .. }
                | Self::Wired8021x { .. }
                | Self::HotspotStart { .. }
                | Self::BluetoothSearch
                | Self::BluetoothPair(_)
                | Self::PrinterAdd(_)
        )
    }
    /// Audio and compositor-local displays may change without the host-system opt-in.
    pub fn audio(&self) -> bool {
        matches!(
            self,
            Self::Display(_)
                | Self::RestoreDisplay(_)
                | Self::OutputVolume(_)
                | Self::PlaybackVolume { .. }
                | Self::OutputMute(_)
                | Self::InputVolume(_)
                | Self::InputMute(_)
                | Self::MicrophoneCleanup(_)
                | Self::AudioDevice(_)
                | Self::BluetoothAudioProfile { .. }
                | Self::AgentRevokeIdentity(_)
                | Self::AgentRevokePermission { .. }
                | Self::AgentAppGrant { .. }
                | Self::AgentClearActivity
                | Self::DefaultApp { .. }
                | Self::AppPermission { .. }
                | Self::ScreenSharingRevoke(_)
        )
    }
    pub fn same_slot(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Display(_) | Self::RestoreDisplay(_),
                Self::Display(_) | Self::RestoreDisplay(_),
            ) => true,
            (Self::AudioDevice(a), Self::AudioDevice(b)) => a.kind == b.kind,
            (
                Self::PlaybackVolume {
                    index: a,
                    client: ac,
                    ..
                },
                Self::PlaybackVolume {
                    index: b,
                    client: bc,
                    ..
                },
            ) => a == b && ac == bc,
            (Self::DefaultApp { kind: a, .. }, Self::DefaultApp { kind: b, .. }) => a == b,
            (Self::StartupApp { id: a, .. }, Self::StartupApp { id: b, .. }) => a == b,
            (Self::GameModeOption(a, _), Self::GameModeOption(b, _)) => a == b,
            (
                Self::AppPermission {
                    app: a, kind: x, ..
                },
                Self::AppPermission {
                    app: b, kind: y, ..
                },
            ) => a == b && x == y,
            (Self::Trust { connection: a, .. }, Self::Trust { connection: b, .. })
            | (Self::Dns { connection: a, .. }, Self::Dns { connection: b, .. })
            | (Self::Ipv4 { connection: a, .. }, Self::Ipv4 { connection: b, .. })
            | (Self::Ipv6 { connection: a, .. }, Self::Ipv6 { connection: b, .. })
            | (Self::Wired8021x { device: a, .. }, Self::Wired8021x { device: b, .. })
            | (
                Self::BluetoothAudioProfile { address: a, .. },
                Self::BluetoothAudioProfile { address: b, .. },
            )
            | (Self::Metered { connection: a, .. }, Self::Metered { connection: b, .. }) => a == b,
            (
                Self::OutputVolume(_)
                | Self::OutputMute(_)
                | Self::InputVolume(_)
                | Self::InputMute(_)
                | Self::MicrophoneCleanup(_)
                | Self::WifiRadio(_)
                | Self::Proxy(_)
                | Self::Airplane(_)
                | Self::VpnLock(_)
                | Self::Firewall(_)
                | Self::Bluetooth(_)
                | Self::PowerProfile(_)
                | Self::DefaultPrinter(_)
                | Self::Ntp(_)
                | Self::SetTime(_)
                | Self::Timezone(_)
                | Self::Hostname(_)
                | Self::HomeHistory(_)
                | Self::BackupSchedule(_)
                | Self::CriticalBattery { .. }
                | Self::MemoryPolicy { .. }
                | Self::TemporaryStorage(_),
                _,
            ) => std::mem::discriminant(self) == std::mem::discriminant(other),
            // One-off actions on different targets must all run.
            _ => false,
        }
    }
}

impl Reading {
    /// Shows a request's expected outcome until the next reading confirms it.
    pub fn apply(&mut self, request: &Request) {
        match (self, request) {
            (Self::Network(network), Request::Proxy(config)) => {
                network.proxy = Some(config.clone());
            }
            (Self::Agents(a), Request::AgentRevokeIdentity(id)) => {
                for identity in a.identities.iter_mut().filter(|i| i.id == *id) {
                    identity.revoked = true;
                }
            }
            (
                Self::Agents(a),
                Request::AgentRevokePermission {
                    agent,
                    app,
                    function,
                },
            ) => {
                a.permissions.retain(|p| {
                    !(p.agent_id == *agent && p.app_id == *app && p.function_id == *function)
                });
            }
            (Self::Agents(a), Request::AgentAppGrant { agent, app, grant }) => {
                a.permissions.retain_mut(|p| {
                    if p.app_grant.is_none() || p.agent_id != *agent || p.app_id != *app {
                        return true;
                    }
                    p.app_grant = *grant;
                    grant.is_some()
                });
            }
            (Self::Agents(a), Request::AgentClearActivity) => a.activity.clear(),
            (Self::Apps(a), Request::ScreenSharingRevoke(id)) => {
                a.screen_sharing.grants.retain(|grant| grant.id != *id);
            }
            (Self::Apps(a), Request::DefaultApp { kind, id }) => {
                a.defaults.current.insert(*kind, id.clone());
            }
            (Self::Apps(a), Request::StartupApp { id, enabled, .. }) => {
                let startup = &mut a.startup;
                if let Some(at) = startup.candidates.iter().position(|c| c.id == *id) {
                    let candidate = startup.candidates.remove(at);
                    startup.apps.push(crate::startup_apps::App {
                        id: candidate.id,
                        name: candidate.name,
                        icon: candidate.icon,
                        command: String::new(),
                        enabled: *enabled,
                        reason: None,
                        user_override: true,
                        can_enable: true,
                        review: candidate.review,
                    });
                }
                for app in startup.apps.iter_mut().filter(|app| app.id == *id) {
                    app.enabled = *enabled;
                    app.user_override = true;
                }
            }
            (Self::Apps(a), Request::AppPermission { app, kind, allowed }) => {
                let grants = a
                    .permissions
                    .apps
                    .iter_mut()
                    .flatten()
                    .filter(|known| known.id == *app)
                    .flat_map(|known| known.grants.iter_mut());
                for grant in grants.filter(|grant| grant.0 == *kind) {
                    grant.1 = *allowed;
                }
            }
            (Self::Display(d), Request::RestoreDisplay(previous)) => {
                let layout = display::rollback(d, previous);
                Self::apply_display(d, &layout);
            }
            (Self::Display(d), Request::Display(layout)) => {
                Self::apply_display(d, layout);
            }
            (Self::Sound(s), Request::OutputVolume(v)) => {
                s.output.get_or_insert_default().percent = *v;
            }
            (
                Self::Sound(s),
                Request::PlaybackVolume {
                    index,
                    client,
                    percent,
                },
            ) => {
                if let Some(stream) = s
                    .playback
                    .iter_mut()
                    .flatten()
                    .find(|stream| stream.index == *index && stream.client == *client)
                {
                    stream.level.percent = *percent;
                }
            }
            (Self::Sound(s), Request::OutputMute(m)) => s.output.get_or_insert_default().muted = *m,
            (Self::Sound(s), Request::InputVolume(v)) => {
                s.input.get_or_insert_default().percent = *v;
            }
            (Self::Sound(s), Request::InputMute(m)) => s.input.get_or_insert_default().muted = *m,
            (Self::Sound(s), Request::MicrophoneCleanup(on)) => s.microphone_cleanup = Some(*on),
            (Self::Sound(s), Request::AudioDevice(device)) => {
                if let Some(devices) = s.devices.as_mut() {
                    match device.kind {
                        crate::audio_devices::Kind::Output => devices.output = Some(device.serial),
                        crate::audio_devices::Kind::Input => devices.input = Some(device.serial),
                    }
                }
            }
            (Self::Network(n), Request::WifiRadio(on)) => {
                n.wifi_radio = Some(*on);
                if !on {
                    for point in &mut n.access_points {
                        point.active = false;
                    }
                }
            }
            (Self::Network(n), Request::Vpn(uuid, on)) => {
                for vpn in n.vpns.iter_mut().filter(|v| v.uuid == *uuid) {
                    vpn.active = *on;
                }
            }
            (Self::Network(n), Request::VpnRemove(uuid)) => n.vpns.retain(|v| v.uuid != *uuid),
            (Self::Network(n), Request::VpnRouteAll { uuid, all }) => {
                for vpn in n
                    .vpns
                    .iter_mut()
                    .filter(|v| v.uuid == *uuid)
                    .filter_map(|v| v.vpn.as_mut())
                {
                    vpn.route_all = *all;
                    vpn.covers = None;
                }
            }
            (Self::Network(n), Request::VpnMetered { uuid, metered }) => {
                for vpn in n
                    .vpns
                    .iter_mut()
                    .filter(|v| v.uuid == *uuid)
                    .filter_map(|v| v.vpn.as_mut())
                {
                    vpn.metered = *metered;
                }
            }
            (Self::Network(n), Request::VpnUsername { uuid, name }) => {
                for vpn in n
                    .vpns
                    .iter_mut()
                    .filter(|v| v.uuid == *uuid)
                    .filter_map(|v| v.vpn.as_mut())
                {
                    if vpn.sign_in.is_some() {
                        vpn.sign_in = Some(Some(name.trim().to_owned()));
                    }
                }
            }
            (Self::Network(n), Request::ConnectivityChecks(on)) => {
                if n.connectivity.checks.is_some() {
                    n.connectivity.checks = Some(*on);
                }
            }
            (Self::Bluetooth(b), Request::Bluetooth(on)) => {
                if let Some(adapter) = b.adapter.as_mut() {
                    adapter.powered = *on;
                }
            }
            (Self::Network(n), Request::Airplane(on)) => {
                n.wifi_radio = Some(!on);
            }
            (
                Self::Network(n),
                Request::Trust {
                    connection,
                    trusted,
                },
            ) => {
                for i in n
                    .interfaces
                    .iter_mut()
                    .filter(|i| i.connection_uuid == *connection)
                {
                    i.profile.get_or_insert_default().trusted = *trusted;
                }
            }
            (
                Self::Network(n),
                Request::Dns {
                    connection,
                    servers,
                },
            ) => {
                for i in n
                    .interfaces
                    .iter_mut()
                    .filter(|i| i.connection == *connection)
                {
                    i.profile.get_or_insert_default().dns.clone_from(servers);
                }
            }
            (Self::Network(n), Request::Ipv4 { connection, manual }) => {
                for i in n
                    .interfaces
                    .iter_mut()
                    .filter(|i| i.connection == *connection)
                {
                    i.profile.get_or_insert_default().ipv4.clone_from(manual);
                }
            }
            (Self::Network(n), Request::Ipv6 { connection, config }) => {
                for i in n
                    .interfaces
                    .iter_mut()
                    .filter(|i| i.connection == *connection)
                {
                    i.profile.get_or_insert_default().ipv6.clone_from(config);
                }
            }
            (
                Self::Network(n),
                Request::Wired8021x {
                    device, security, ..
                },
            ) => {
                for i in n.interfaces.iter_mut().filter(|i| i.device == *device) {
                    i.profile
                        .get_or_insert_default()
                        .wired_security
                        .clone_from(security);
                }
            }
            (Self::Bluetooth(b), Request::BluetoothAudioProfile { address, profile }) => {
                for audio in b
                    .devices
                    .iter_mut()
                    .filter(|d| d.address == *address)
                    .filter_map(|d| d.audio.as_mut())
                {
                    audio.current = Some(*profile);
                }
            }
            (
                Self::Network(n),
                Request::Metered {
                    connection,
                    metered,
                },
            ) => {
                for i in n
                    .interfaces
                    .iter_mut()
                    .filter(|i| i.connection == *connection)
                {
                    let profile = i.profile.get_or_insert_default();
                    profile.metered = *metered == Some(true);
                    profile.metered_automatic = metered.is_none();
                    // NetworkManager decides again; until it is read back, claim no decision.
                    if metered.is_none()
                        && let Some(details) = i.details.as_mut()
                    {
                        details.metered = None;
                    }
                }
            }
            (Self::Network(n), Request::VpnLock(on)) => n.vpn_lock = Some(*on),
            (Self::Network(n), Request::Firewall(on)) => {
                if let Some(f) = n.firewall.as_mut() {
                    f.running = *on;
                }
            }
            (Self::Network(n), Request::Forget(ssid, security)) => {
                n.wifi.retain(|c| !c.joins(ssid, *security));
                for p in n.access_points.iter_mut().filter(|p| p.is(ssid, *security)) {
                    p.saved = false;
                    p.active = false;
                }
            }
            (Self::Bluetooth(b), Request::BluetoothRemove(address)) => {
                b.devices.retain(|d| d.address != *address);
            }
            (Self::Bluetooth(b), Request::BluetoothPair(address)) => {
                if let Some(index) = b.nearby.iter().position(|d| d.address == *address) {
                    let mut device = b.nearby.remove(index);
                    device.paired = true;
                    device.connected = true;
                    b.devices.insert(0, device);
                }
            }
            (Self::Printers(p), Request::PrinterAdd(found)) => {
                let name = printer_queue_name(&found.name);
                if !p.printers.iter().any(|x| x.name == name) {
                    p.printers.push(Printer {
                        name,
                        state: PrinterState::Idle,
                        alert: None,
                        default: p.printers.is_empty(),
                    });
                }
            }
            (Self::Printers(p), Request::PrinterRemove(name)) => {
                p.printers.retain(|x| x.name != *name);
            }
            (Self::Printers(p), Request::PrinterPause(name, paused)) => {
                for printer in p.printers.iter_mut().filter(|x| x.name == *name) {
                    printer.state = match (*paused, printer.state) {
                        (true, PrinterState::Printing | PrinterState::Pausing) => {
                            PrinterState::Pausing
                        }
                        (true, _) => PrinterState::Paused,
                        (false, PrinterState::Printing | PrinterState::Pausing) => {
                            PrinterState::Printing
                        }
                        (false, _) => PrinterState::Idle,
                    };
                }
            }
            (Self::Printers(p), Request::JobCancel(id)) => p.jobs.retain(|job| job.id != *id),
            (Self::DateTime(c), Request::Timezone(zone)) => c.timezone = Some(zone.clone()),
            (Self::Bluetooth(b), Request::BluetoothDevice(address, on)) => {
                for device in b.devices.iter_mut().filter(|d| d.address == *address) {
                    device.connected = *on;
                }
            }
            (Self::Power(p), Request::PowerProfile(profile)) => {
                if let Some(profiles) = p.profiles.as_mut() {
                    profiles.active.clone_from(profile);
                }
            }
            (Self::Printers(p), Request::DefaultPrinter(name)) => {
                for printer in &mut p.printers {
                    printer.default = printer.name == *name;
                }
            }
            (Self::DateTime(c), Request::Ntp(on)) => c.ntp = Some(*on),
            (Self::Safety(Backed::Ready(s)), Request::HomeHistory(on)) => s.home_history = *on,
            (Self::Safety(Backed::Ready(s)), Request::BackupSchedule(on)) => {
                s.schedule_enabled = *on;
            }
            (
                Self::Power(Power {
                    critical: Backed::Ready(c),
                    ..
                }),
                Request::CriticalBattery { action, .. },
            ) => c.configured.clone_from(action),
            (
                Self::Power(Power {
                    tmp_storage: Backed::Ready(storage),
                    ..
                }),
                Request::TemporaryStorage(mode),
            ) => storage.configured = Some(mode.clone()),
            _ => {}
        }
    }
    pub fn panel(&self) -> Panel {
        match self {
            Self::Display(_) => Panel::Display,
            Self::Network(_) => Panel::Network,
            Self::Bluetooth(_) => Panel::Bluetooth,
            Self::Sound(_) => Panel::Sound,
            Self::Power(_) => Panel::Power,
            Self::Printers(_) => Panel::Printers,
            Self::DateTime(_) => Panel::DateTime,
            Self::About(_) => Panel::About,
            Self::Updates(_) => Panel::Updates,
            Self::Safety(_) => Panel::Safety,
            Self::Agents(_) => Panel::Agents,
            Self::Apps(_) => Panel::Apps,
        }
    }
}

fn agents() -> Agents {
    use crate::agent_center;
    if !agent_center::available() {
        return Agents::default();
    }
    let read = || -> Result<Agents, String> {
        Ok(Agents {
            available: true,
            error: None,
            identities: agent_center::credentials()?,
            permissions: agent_center::permissions()?,
            activity: agent_center::activity(100)?,
        })
    };
    read().unwrap_or_else(|error| Agents {
        available: true,
        error: Some(error),
        ..Agents::default()
    })
}

pub fn keyboard_catalog() -> Vec<(String, String)> {
    let rules = [
        "/usr/share/X11/xkb/rules/base.lst",
        "/usr/share/xkeyboard-config-2/rules/base.lst",
    ];
    let mut layouts = rules
        .iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
        .map(|t| xkb_layouts(&t))
        .unwrap_or_default();
    layouts.retain(|(code, _)| code != "custom");
    layouts.sort_by(|a, b| a.1.cmp(&b.1));
    layouts
}

pub fn keyboard_layouts() -> (Vec<(String, String)>, Vec<String>) {
    (
        keyboard_catalog(),
        crate::desktop_preferences::system_keyboard().entries(),
    )
}

pub fn layout_matches(code: &str, name: &str, localized: &str, query: &str) -> bool {
    static REGIONS: std::sync::LazyLock<std::collections::HashMap<&str, &str>> =
        std::sync::LazyLock::new(|| {
            include_str!("keyboard_countries.tsv")
                .lines()
                .filter_map(|s| s.split_once('\t'))
                .collect()
        });
    let base = split_layout_entry(code).0;
    let aliases = REGIONS.get(base).copied().unwrap_or_default();
    query.split_whitespace().all(|word| {
        aliases.contains(word)
            || code.to_lowercase().contains(word)
            || name.to_lowercase().contains(word)
            || localized.to_lowercase().contains(word)
    })
}

pub fn initial_layouts(entry: &str) -> Vec<String> {
    use xkbcommon::xkb;
    let (layout, variant) = split_layout_entry(entry);
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let latin = xkb::Keymap::new_from_names(
        &context,
        "evdev",
        "",
        layout,
        variant.unwrap_or_default(),
        None,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    )
    .is_some_and(|map| {
        (10..=61)
            .filter(|&key| {
                let symbols = map.key_get_syms_by_level(xkb::Keycode::new(key), 0, 0);
                symbols.iter().any(|&sym| {
                    xkb::keysym_to_utf8(sym).starts_with(|c: char| c.is_ascii_alphabetic())
                })
            })
            .count()
            >= 20
    });
    if latin || entry == "us" {
        vec![entry.to_owned()]
    } else {
        vec!["us".into(), entry.to_owned()]
    }
}

pub(crate) fn valid_layout(code: &str) -> bool {
    (2..=12).contains(&code.len())
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// A layout code, optionally with an XKB variant: `de` or `de(nodeadkeys)`.
pub fn valid_layout_entry(entry: &str) -> bool {
    let (layout, variant) = split_layout_entry(entry);
    valid_layout(layout)
        && variant.is_none_or(|variant| {
            (1..=32).contains(&variant.len())
                && variant
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        })
}

/// Splits `us(intl)` into its layout and variant.
pub fn split_layout_entry(entry: &str) -> (&str, Option<&str>) {
    match entry
        .strip_suffix(')')
        .and_then(|rest| rest.split_once('('))
    {
        Some((layout, variant)) => (layout, Some(variant)),
        None => (entry, None),
    }
}

const PROFILE_SERVICES: [(&str, &str, &str); 2] = [
    (
        "org.freedesktop.UPower.PowerProfiles",
        "/org/freedesktop/UPower/PowerProfiles",
        "org.freedesktop.UPower.PowerProfiles",
    ),
    (
        "net.hadess.PowerProfiles",
        "/net/hadess/PowerProfiles",
        "net.hadess.PowerProfiles",
    ),
];

/// Localized failure shown when NetworkManager cannot configure the address.
pub fn wifi_address_error() -> &'static str {
    enzimos_shell::i18n::tr("shell-the-network-could-not-assign-an-ip-address")
}

#[derive(Clone)]
pub struct SystemSettings {
    pub(super) controls: SystemControls,
    /// Uses sample data without touching the host.
    pub demo: bool,
    pub writes_allowed: bool,
    // Connected on first use: activation starts the backend.
    pub(super) enzimos: std::sync::Arc<BackendCell>,
}

/// The backend connection. A failed connection is retried after a short pause,
/// so Settings reaches a backend that an update restarted or that started late.
#[derive(Default)]
pub(super) struct BackendCell {
    state: tokio::sync::Mutex<BackendState>,
    /// The backend answered at least once. A later outage, such as an update
    /// restarting it, does not make this system one without the backend.
    reached: std::sync::atomic::AtomicBool,
}

#[derive(Default)]
enum BackendState {
    #[default]
    Unknown,
    Connected(enzimos::Backend),
    Failed(std::time::Instant),
    #[cfg(test)]
    Absent,
}

impl BackendCell {
    const RETRY: std::time::Duration = std::time::Duration::from_secs(5);

    #[cfg(test)]
    pub(super) fn absent() -> Self {
        Self {
            state: tokio::sync::Mutex::new(BackendState::Absent),
            reached: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Forget a connection that stopped answering, so the next use connects again.
    pub(super) async fn invalidate(&self) {
        let mut state = self.state.lock().await;
        if matches!(*state, BackendState::Connected(_)) {
            *state = BackendState::Failed(std::time::Instant::now());
        }
    }

    async fn get(&self) -> Option<enzimos::Backend> {
        let mut state = self.state.lock().await;
        match &*state {
            BackendState::Connected(backend) => return Some(backend.clone()),
            BackendState::Failed(at) if at.elapsed() < Self::RETRY => return None,
            #[cfg(test)]
            BackendState::Absent => return None,
            _ => {}
        }
        let backend = enzimos::Backend::connect().await;
        *state = match &backend {
            Some(backend) => {
                self.reached
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                BackendState::Connected(backend.clone())
            }
            None => BackendState::Failed(std::time::Instant::now()),
        };
        backend
    }
}
type SystemdJob = (
    u32,
    String,
    String,
    String,
    zbus::zvariant::OwnedObjectPath,
    zbus::zvariant::OwnedObjectPath,
);

async fn recovery_jobs(bus: &zbus::Connection) -> zbus::Result<Option<enzimos::RecoveryJob>> {
    let reply = bus
        .call_method(
            Some("org.freedesktop.systemd1"),
            "/org/freedesktop/systemd1",
            Some("org.freedesktop.systemd1.Manager"),
            "ListJobs",
            &(),
        )
        .await?;
    let jobs: Vec<SystemdJob> = reply.body().deserialize()?;
    Ok(jobs
        .iter()
        .filter_map(|(_, unit, kind, _, _, _)| {
            if kind != "start" {
                return None;
            }
            match unit.as_str() {
                "enzimos-recovery-image.service" => Some(enzimos::RecoveryJob::BuildImage),
                "enzimos-recovery-env-publish.service" => {
                    Some(enzimos::RecoveryJob::PublishEnvironment)
                }
                _ => None,
            }
        })
        .max_by_key(|job| *job == enzimos::RecoveryJob::BuildImage))
}

/// Whether a recovery image build or publication is starting.
pub async fn recovery_preparing() -> bool {
    recovery_job().await.is_some()
}

async fn recovery_job() -> Option<enzimos::RecoveryJob> {
    crate::bus::bounded(async {
        let bus = crate::bus::system().await?;
        if let Some(job) = recovery_jobs(&bus).await.ok().flatten() {
            return Some(job);
        }
        // A unit can still be running after systemd has finished its start job.
        for (unit, job) in [
            ("enzimos-recovery-image.service", enzimos::RecoveryJob::BuildImage),
            (
                "enzimos-recovery-env-publish.service",
                enzimos::RecoveryJob::PublishEnvironment,
            ),
        ] {
            if setup_unit_running(&bus, unit).await {
                return Some(job);
            }
        }
        None
    })
    .await
    .flatten()
}

/// Work that finishes setting up a new installation in the background.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupWork {
    RecoveryImage,
    RecoveryEnvironment,
    Acceleration,
}

impl SetupWork {
    pub fn is_recovery(self) -> bool {
        matches!(self, Self::RecoveryImage | Self::RecoveryEnvironment)
    }
}

const AI_FIRST_BOOT: &str = "enzimos-ai-first-boot.service";

/// The setup work that is running or still scheduled, recovery first.
pub async fn setup_work() -> Option<SetupWork> {
    setup_status(true).await
}

/// A running setup job that needs the package manager. A waiting timer is harmless.
pub async fn update_blocker() -> Option<SetupWork> {
    setup_status(false).await
}

async fn setup_status(include_timer: bool) -> Option<SetupWork> {
    match recovery_job().await {
        Some(enzimos::RecoveryJob::BuildImage) => return Some(SetupWork::RecoveryImage),
        Some(_) => return Some(SetupWork::RecoveryEnvironment),
        None => {}
    }
    crate::bus::bounded(async {
        let bus = crate::bus::system().await?;
        let reply = bus
            .call_method(
                Some("org.freedesktop.systemd1"),
                "/org/freedesktop/systemd1",
                Some("org.freedesktop.systemd1.Manager"),
                "ListJobs",
                &(),
            )
            .await
            .ok()?;
        let jobs: Vec<SystemdJob> = reply.body().deserialize().ok()?;
        let queued = jobs.iter().any(|(_, unit, ..)| {
            unit == AI_FIRST_BOOT || unit == "enzimos-ai-hardware-setup.service"
        });
        // The timer waits until shortly after boot before it queues the service.
        let scheduled = include_timer
            && unit_property(&bus, "enzimos-ai-first-boot.timer", "SubState")
                .await
                .is_ok_and(|state| state == "waiting");
        let running = unit_state(&bus, AI_FIRST_BOOT)
            .await
            .is_ok_and(|state| state == "activating");
        (queued || scheduled || running).then_some(SetupWork::Acceleration)
    })
    .await
    .flatten()
}

// A simple service finishes its start job before the publisher releases the
// package lock. An exited oneshot can remain active indefinitely.
async fn setup_unit_running(bus: &zbus::Connection, unit: &str) -> bool {
    let Ok(active) = unit_state(bus, unit).await else {
        return false;
    };
    unit_property(bus, unit, "SubState")
        .await
        .is_ok_and(|sub| unit_working(&active, &sub))
}

/// A unit that only waits for its next attempt reports "activating" but holds nothing.
fn unit_working(active: &str, sub: &str) -> bool {
    match active {
        "activating" => !matches!(sub, "auto-restart" | "auto-restart-queued"),
        "active" => sub == "running",
        _ => false,
    }
}

async fn unit_state(bus: &zbus::Connection, unit: &str) -> zbus::Result<String> {
    unit_property(bus, unit, "ActiveState").await
}

async fn unit_property(bus: &zbus::Connection, unit: &str, property: &str) -> zbus::Result<String> {
    let manager = zbus::Proxy::new(
        bus,
        "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
    )
    .await?;
    let path: zbus::zvariant::OwnedObjectPath = manager.call("GetUnit", &(unit,)).await?;
    zbus::Proxy::new(bus, "org.freedesktop.systemd1", path, "org.freedesktop.systemd1.Unit")
        .await?
        .get_property(property)
        .await
}

/// Why an update check that failed did so, when the system knows.
fn update_check_failure(busy: bool) -> String {
    if busy {
        tr("shell-update-check-busy").into()
    } else {
        tr("shell-update-check-failed").into()
    }
}

async fn recovery_status() -> Option<enzimos::RecoveryJob> {
    crate::bus::bounded(async {
        let bus = crate::bus::system().await?;
        recovery_status_for(&bus).await.ok().flatten()
    })
    .await
    .flatten()
}

async fn recovery_status_for(bus: &zbus::Connection) -> zbus::Result<Option<enzimos::RecoveryJob>> {
    if let Some(job) = recovery_jobs(bus).await? {
        return Ok(Some(job));
    }
    let manager = zbus::Proxy::new(
        bus,
        "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
    )
    .await?;
    let path: zbus::zvariant::OwnedObjectPath = manager
        .call("GetUnit", &("enzimos-recovery-env-publish.service",))
        .await?;
    let unit = zbus::Proxy::new(
        bus,
        "org.freedesktop.systemd1",
        path.clone(),
        "org.freedesktop.systemd1.Unit",
    )
    .await?;
    let state: String = unit.get_property("ActiveState").await?;
    if state == "failed" {
        return Ok(Some(enzimos::RecoveryJob::PublicationFailed));
    }
    // The publisher exits 78 when the startup partition has no room for a new copy.
    let service = zbus::Proxy::new(
        bus,
        "org.freedesktop.systemd1",
        path,
        "org.freedesktop.systemd1.Service",
    )
    .await?;
    let status: Option<i32> = service.get_property("ExecMainStatus").await.ok();
    Ok((status == Some(78)).then_some(enzimos::RecoveryJob::NoSpace))
}

fn recovery_wait_message(job: enzimos::RecoveryJob) -> String {
    let title = match job {
        enzimos::RecoveryJob::BuildImage => tr("shell-recovery-image-is-being-prepared"),
        enzimos::RecoveryJob::PublishEnvironment => {
            tr("shell-recovery-environment-is-being-published")
        }
        enzimos::RecoveryJob::PublicationFailed => {
            return tr("shell-recovery-environment-publication-failed").into();
        }
        enzimos::RecoveryJob::NoSpace => {
            return tr("shell-recovery-environment-not-updated-no-space").into();
        }
    };
    format!("{title}. {}", tr("shell-updates-recovery-try-again"))
}

fn recovery_update_message() -> String {
    recovery_wait_message(enzimos::RecoveryJob::BuildImage)
}

pub enum LongJobOutcome {
    Completed(bool),
    ReviewChanged,
}

impl SystemSettings {
    pub fn from_environment() -> Self {
        let preview = crate::desktop_session::mode().nested();
        let demo = std::env::var("ENZUI_SYSTEM_SETTINGS_DEMO").as_deref() == Ok("1");
        Self {
            controls: SystemControls::from_environment(),
            demo,
            writes_allowed: demo
                || !preview
                || std::env::var("ENZUI_ALLOW_SYSTEM_CHANGES").as_deref() == Ok("1"),
            enzimos: Default::default(),
        }
    }
    /// The native PipeWire audio tool, when the real backend supports microphone testing.
    pub fn microphone_test_tool(&self) -> Option<std::path::PathBuf> {
        if self.demo || self.controls.tool("wpctl").is_none() {
            return None;
        }
        self.controls.tool("pw-cat")
    }
    /// The enzimOS system backend, when this system has one.
    pub async fn enzimos(&self) -> Option<enzimos::Backend> {
        if self.demo {
            return None;
        }
        self.enzimos.get().await
    }
    /// Whether the enzimOS pages apply here (always with sample data).
    pub async fn has_enzimos(&self) -> bool {
        self.demo
            || self.enzimos().await.is_some()
            || self
                .enzimos
                .reached
                .load(std::sync::atomic::Ordering::Relaxed)
    }
    /// What this computer offers, with `dev.enzim.System1` asked once
    /// for this backend (everything with sample data).
    pub async fn platform(&self) -> crate::platform::Platform {
        if self.demo {
            return crate::platform::Platform::everything();
        }
        // Bus activation is bounded independently of ordinary Settings pages.
        let system1 = tokio::time::timeout(std::time::Duration::from_secs(30), self.has_enzimos())
            .await
            .unwrap_or(false);
        crate::platform::detect(&self.controls, system1).await
    }
    /// Runs the same fixed update refresh service as the automatic timer.
    pub async fn check_updates(&self) -> Result<(), String> {
        if !self.writes_allowed {
            return Err(tr("shell-system-changes-are-off-in-this-preview").into());
        }
        if self.demo {
            return Ok(());
        }
        if let Some(job) = recovery_job().await {
            return Err(recovery_wait_message(job));
        }
        let refresh = self
            .controls
            .run_with(
                "systemctl",
                &["--job-mode=fail", "start", "enzimos-update-refresh.service"],
                None,
                std::time::Duration::from_secs(3 * 3600 + 60),
            )
            .await
            .map(drop);
        match refresh {
            Ok(()) => Ok(()),
            Err(_) => {
                if let Some(job) = recovery_job().await {
                    return Err(recovery_wait_message(job));
                }
                // The refresh service cannot say why it stopped; a backend
                // that is busy with another change is the usual reason during setup.
                let busy = match self.enzimos().await {
                    Some(backend) => matches!(
                        backend.query("system").await,
                        Err(enzimos::Refusal::Code(code))
                            if matches!(code.as_str(), "service-busy" | "job-store-busy")
                    ),
                    None => false,
                };
                Err(update_check_failure(busy))
            }
        }
    }

    /// Restarts the computer, after an update has been staged.
    pub async fn reboot(&self) -> Result<(), String> {
        if !self.writes_allowed || self.demo {
            return Err(tr("shell-restarting-is-off-in-this-preview").into());
        }
        self.controls.run("systemctl", &["reboot"]).await.map(drop)
    }
    /// Runs a backup or update to its end.
    pub async fn long_job(
        &self,
        job: LongJob,
        review: Option<&str>,
        on_update_phase: impl FnMut(UpdateJobPhase),
    ) -> Result<LongJobOutcome, String> {
        if !self.writes_allowed {
            return Err(tr("shell-system-changes-are-off-in-this-preview").into());
        }
        if self.demo {
            if job == LongJob::InstallUpdates {
                let mut on_update_phase = on_update_phase;
                on_update_phase(UpdateJobPhase::Installing);
            }
            tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
            demo::long_job(job);
            return Ok(LongJobOutcome::Completed(true));
        }
        if job == LongJob::InstallUpdates && recovery_preparing().await {
            return Err(recovery_update_message());
        }
        let backend = self
            .enzimos()
            .await
            .ok_or_else(|| enzimos::Refusal::Unavailable.message())?;
        let hours = std::time::Duration::from_secs(3 * 3600);
        let (schema, operation) = match job {
            LongJob::BackupNow => (3, "backup-create"),
            LongJob::InstallUpdates => (5, "update-apply"),
            LongJob::RetryRecovery => (34, "recovery-preparation-retry"),
            LongJob::RecoverUpdate => (35, "update-recovery"),
        };
        let started = chrono::Utc::now().timestamp();
        let response = if job == LongJob::InstallUpdates {
            match backend.plan(schema, operation, None).await {
                Ok(plan)
                    if review.is_none()
                        || plan.reply["rolling_review_sha256"].as_str() == review =>
                {
                    backend
                        .finish_observed(&plan, hours, on_update_phase, |_| {})
                        .await
                }
                Ok(_) => Err(enzimos::Refusal::Code("job-plan-changed".into())),
                Err(error) => Err(error),
            }
        } else if matches!(job, LongJob::RetryRecovery | LongJob::RecoverUpdate) {
            match backend.plan(schema, operation, None).await {
                Ok(plan) => {
                    backend
                        .finish_observed(&plan, hours, on_update_phase, |_| {})
                        .await
                }
                Err(error) => Err(error),
            }
        } else {
            backend.run(schema, operation, None, hours).await
        };
        match response {
            Ok(result) if job == LongJob::InstallUpdates => match result["status"].as_str() {
                Some("up-to-date") => Ok(LongJobOutcome::Completed(false)),
                Some("prepared-not-rebooted" | "prepared-manual-boot") => {
                    Ok(LongJobOutcome::Completed(true))
                }
                Some("postponed") => Err(tr("shell-rolling-update-postponed").into()),
                Some("review-changed") => Ok(LongJobOutcome::ReviewChanged),
                Some("failed-no-change") => Err(enzimos::update_failure_message(
                    result["message"].as_str().unwrap_or_default(),
                )),
                _ => Err(enzimos::Refusal::Invalid.message()),
            },
            Ok(_) => Ok(LongJobOutcome::Completed(true)),
            // update-apply plans only against an update the system has already
            // been given (a signed local package set); without one it refuses.
            Err(enzimos::Refusal::Code(code))
                if job == LongJob::InstallUpdates && code == "job-plan-changed" =>
            {
                Ok(LongJobOutcome::ReviewChanged)
            }
            Err(enzimos::Refusal::Code(code))
                if job == LongJob::InstallUpdates && code == "job-plan-invalid" =>
            {
                Err(tr("shell-no-update-is-ready-to-install-on-this-computer").into())
            }
            Err(enzimos::Refusal::NotPrepared) if job == LongJob::InstallUpdates => {
                Err(tr("shell-no-update-could-be-prepared-so-nothing-was-changed").into())
            }
            // A backup refused before it captured anything ends `uncertain`
            // in the job ledger; its run status says why.
            Err(enzimos::Refusal::Uncertain) if job == LongJob::BackupNow => {
                let recorded = backend.slow_query("backups").await.ok().and_then(|status| {
                    let run = &status["run"];
                    (run["state"] == "failed"
                        && run["at"]
                            .as_i64()
                            .or_else(|| run["since"].as_i64())
                            .is_some_and(|at| at >= started))
                    .then(|| run["code"].as_str().map(backup_remote::error_message))
                    .flatten()
                });
                Err(recorded.unwrap_or_else(|| enzimos::Refusal::Uncertain.message()))
            }
            Err(enzimos::Refusal::Code(code))
                if job == LongJob::InstallUpdates
                    && code == "service-busy"
                    && recovery_preparing().await =>
            {
                Err(recovery_update_message())
            }
            Err(refusal) => Err(refusal.message()),
        }
    }
    pub fn allows(&self, request: &Request) -> bool {
        request.audio() || self.writes_allowed
    }
    /// Pairs a nearby device, sending BlueZ's questions to `ask`.
    pub async fn pair_device(
        &self,
        address: &str,
        ask: impl Fn(pairing::Prompt) + Send + Sync + 'static,
    ) -> Result<(), String> {
        if !self.writes_allowed {
            return Err(tr("shell-system-changes-are-off-in-this-preview").into());
        }
        if self.demo {
            tokio::time::sleep(std::time::Duration::from_millis(900)).await;
            demo::apply(&Request::BluetoothPair(address.to_owned()));
            return Ok(());
        }
        pairing::pair(address, ask).await
    }
    pub async fn printers_nearby(&self) -> Vec<Discovered> {
        if self.demo {
            return vec![
                Discovered {
                    name: tr("shell-office-colour-mfp").into(),
                    uri: "ipp://office-mfp.local:631/ipp/print".into(),
                    driver: None,
                    unsupported: false,
                },
                Discovered {
                    name: "EPSON Stylus Photo R220".into(),
                    uri: "usb://EPSON/Stylus%20Photo%20R220".into(),
                    driver: Some((
                        "gutenprint.5.3://escp2-r220/expert".into(),
                        "Epson Stylus Photo R220 - CUPS+Gutenprint v5.3.5".into(),
                    )),
                    unsupported: false,
                },
            ];
        }
        self.discover_printers().await
    }
    pub async fn read(&self, panel: Panel) -> Reading {
        if self.demo {
            return demo::reading(panel);
        }
        match panel {
            Panel::Display => Reading::Display(
                tokio::task::spawn_blocking(display::read)
                    .await
                    .unwrap_or_default(),
            ),
            Panel::Network => Reading::Network(self.network().await),
            Panel::Bluetooth => Reading::Bluetooth(self.bluetooth().await),
            Panel::Sound => Reading::Sound(self.sound().await),
            Panel::Power => Reading::Power(self.power().await),
            Panel::Printers => Reading::Printers(self.printers().await),
            Panel::DateTime => Reading::DateTime(self.clock().await),
            Panel::About => Reading::About(Box::new(self.about().await)),
            Panel::Updates => Reading::Updates(self.updates().await),
            Panel::Safety => Reading::Safety(self.safety().await.boxed()),
            Panel::Agents => Reading::Agents(
                tokio::task::spawn_blocking(agents)
                    .await
                    .unwrap_or_default(),
            ),
            Panel::Apps => {
                let inventories = tokio::task::spawn_blocking(|| {
                    let defaults = crate::default_apps::read("");
                    let startup = crate::startup_apps::read();
                    let (screen_sharing, screen_sharing_names) = screen_sharing();
                    let app_names = crate::default_apps::by_window_class()
                        .into_values()
                        .map(|(id, _, class)| (class, crate::default_apps::name(&id).unwrap_or(id)))
                        .collect();
                    let screen_time = crate::screen_time::path()
                        .map(|path| crate::screen_time::load(&path))
                        .unwrap_or_default();
                    Apps {
                        defaults,
                        startup,
                        screen_sharing,
                        screen_sharing_names,
                        app_names,
                        screen_time,
                        ..Apps::default()
                    }
                });
                let supervised_accounts = async {
                    if crate::parental::available().await {
                        Some(
                            crate::parental::standard_accounts()
                                .await
                                .unwrap_or_default(),
                        )
                    } else {
                        None
                    }
                };
                let (inventories, permissions, supervised) = tokio::join!(
                    inventories,
                    crate::app_permissions::read(),
                    supervised_accounts
                );
                Reading::Apps(Apps {
                    permissions,
                    supervised,
                    ..inventories.unwrap_or_default()
                })
            }
        }
    }
}

fn screen_sharing() -> (
    crate::screencast_grants::Listing,
    std::collections::BTreeMap<String, String>,
) {
    use crate::screencast_grants::{Source, path, read, session_path};
    let mut listing = path().map(|path| read(&path)).unwrap_or_default();
    let session = session_path().map(|path| read(&path)).unwrap_or_default();
    listing.grants.extend(session.grants);
    listing.error = listing.error.or(session.error);
    let names = listing
        .grants
        .iter()
        .flat_map(|grant| match &grant.source {
            Source::Window(class) => vec![&grant.app_id, class],
            _ => vec![&grant.app_id],
        })
        .filter_map(|id| crate::default_apps::name(id).map(|name| (id.clone(), name)))
        .collect();
    (listing, names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unmuting_reaches_the_output_whose_volume_was_set() {
        let root = tempfile::tempdir().unwrap();
        let log = root.path().join("log");
        script(
            root.path(),
            "wpctl",
            &format!(
                "case \"$1\" in\ninspect) echo 'id 42, type PipeWire:Interface:Node';;\n*) echo \"$*\" >> '{}';;\nesac",
                log.display()
            ),
        );
        SystemControls::fixture(root.path())
            .apply(&crate::system_controls::Action::Volume(20, true))
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "set-volume --limit 1.0 42 20%\nset-mute 42 0\n"
        );
    }

    #[tokio::test]
    async fn unreadable_print_jobs_are_not_an_empty_list() {
        let root = tempfile::tempdir().unwrap();
        script(
            root.path(),
            "lpstat",
            "case \"$*\" in\n-r) echo 'scheduler is running';;\n*not-completed*) exit 1;;\nesac",
        );
        let mut printers = fixture(root.path()).printers().await;
        assert!(printers.jobs_unread && !printers.printers_unread);
        let job = crate::cups_admin::jobs("Office-7 alice 1024 now\n", "alice");
        printers.keep_from(&Printers {
            jobs: job.clone(),
            ..Printers::default()
        });
        assert_eq!(printers.jobs, job);
    }

    #[test]
    fn a_waiting_print_job_keeps_its_reason() {
        use crate::cups_admin::{JobNote, jobs};
        let text = "Office-7 alice 1024 now\n\tStatus: Unable to locate printer.\n\tAlerts: job-printing\n\tqueued for Office\n\
                    Office-8 alice 1024 now\n\tAlerts: cups-held-for-authentication job-hold-until-specified\n\tqueued for Office\n\
                    Office-9 alice 1024 now\n\tAlerts: none\n\tqueued for Office\n";
        let notes: Vec<_> = jobs(text, "alice").into_iter().map(|job| job.note).collect();
        assert_eq!(
            notes,
            [
                Some(JobNote::Status("Unable to locate printer".into())),
                Some(JobNote::NeedsSignIn),
                None
            ]
        );
    }

    #[test]
    fn networks_sharing_a_name_keep_their_own_security_and_profiles() {
        let saved = |name: &str, ssid: &str, security| SavedConnection {
            name: name.into(),
            kind: ConnectionKind::Wifi,
            active: false,
            uuid: name.into(),
            ssid: Some(ssid.into()),
            security: Some(security),
            vpn: None,
        };
        // A profile's own name can be another network's.
        let profiles = [
            saved("Cafe", "Staff", WifiSecurity::Open),
            saved("Home", "Cafe", WifiSecurity::Personal),
        ];
        let points = parse::access_points("*:Cafe:40:\n :Cafe:80:WPA2\n", &profiles);
        let rows: Vec<_> = points
            .iter()
            .map(|p| (p.security(), p.active, p.saved))
            .collect();
        assert_eq!(
            rows,
            [
                (WifiSecurity::Open, true, false),
                (WifiSecurity::Personal, false, true)
            ]
        );
    }

    #[tokio::test]
    async fn system_settings_behaviour() {
        {
            use crate::desktop_preferences::{CompositorPreferences, SystemKeyboard};
            let system = SystemKeyboard {
                layout: "us,ru".into(),
                variant: ",phonetic_YAZHERTY".into(),
                model: "chromebook".into(),
                options: vec!["grp:ctrl_space_toggle".into()],
            };
            let mut account = CompositorPreferences::default();
            let entries = system.entries();
            assert_eq!(entries, ["us", "ru(phonetic_YAZHERTY)"]);
            account.set_layouts(&entries).unwrap();
            assert_eq!(account.keyboard_with_system(&system), system);
            assert!(layout_matches("latam", "Spanish", "Español", "mexico"));
            assert!(!valid_layout_entry("de(../us)"));
            assert_eq!(initial_layouts("ara"), ["us", "ara"]);
            assert_eq!(initial_layouts("hu"), ["hu"]);
        }
        {
            {
                let ready = Reading::Safety(Backed::Ready(Box::default()));
                let refused = Reading::Safety(Backed::Refused("busy".into()));
                assert!(refused.refused_over(&ready));
                assert!(!refused.refused_over(&refused), "nothing good to keep");
                assert!(
                    !ready.refused_over(&refused),
                    "a good reading always replaces"
                );
                assert!(
                    !Reading::Updates(Backed::Refused("busy".into())).refused_over(&ready),
                    "only the same panel"
                );
                assert!(
                    Reading::Updates(Backed::Refused("busy".into())).refused_over(
                        &Reading::Updates(Backed::Ready(enzimos::SystemState {
                            rolling_update: Some(enzimos::RollingUpdate::InProgress),
                            ..enzimos::SystemState::default()
                        }))
                    )
                );
                assert!(
                    !Reading::Updates(Backed::Refused("busy".into())).refused_over(
                        &Reading::Updates(Backed::Ready(enzimos::SystemState::default()))
                    )
                );
                assert!(
                    !Reading::Safety(Backed::Missing).refused_over(&ready),
                    "a missing backend is not a refusal"
                );
            }
            {
                let mut reading = demo::reading(Panel::Network);
                reading.apply(&Request::WifiRadio(false));
                let Reading::Network(network) = reading else {
                    unreachable!()
                };
                assert_eq!(network.wifi_radio, Some(false));
                assert!(network.access_points.iter().all(|p| !p.active));
                // The metered choice shows at once, including the way back to automatic.
                let connection = network.interfaces[0].connection.clone();
                let mut reading = Reading::Network(network);
                let profile = |reading: &Reading| {
                    let Reading::Network(network) = reading else {
                        unreachable!()
                    };
                    let p = network.interfaces[0].profile.clone().unwrap();
                    (p.metered_automatic, p.metered)
                };
                let detected = |reading: &Reading| {
                    let Reading::Network(network) = reading else {
                        unreachable!()
                    };
                    network.interfaces[0].details.as_ref().unwrap().metered
                };
                for (metered, expected) in [
                    (Some(true), (false, true)),
                    (Some(false), (false, false)),
                    (None, (true, false)),
                ] {
                    reading.apply(&Request::Metered {
                        connection: connection.clone(),
                        metered,
                    });
                    assert_eq!(profile(&reading), expected, "{metered:?}");
                }
                assert_eq!(detected(&reading), None);
                let mut sound = Reading::Sound(Sound::default());
                sound.apply(&Request::OutputVolume(30));
                assert!(matches!(
                    sound,
                    Reading::Sound(Sound {
                        output: Some(Level { percent: 30, .. }),
                        ..
                    })
                ));
            }
        }

        {
            let gated = SystemSettings {
                controls: SystemControls::from_environment(),
                demo: false,
                writes_allowed: false,
                enzimos: Default::default(),
            };
            assert!(gated.allows(&Request::OutputVolume(40)));
            assert!(gated.allows(&Request::InputMute(true)));
            for request in [
                Request::WifiRadio(false),
                Request::Vpn("x".into(), true),
                Request::VpnLock(true),
                Request::Bluetooth(false),
                Request::PowerProfile("performance".into()),
                Request::DefaultPrinter("x".into()),
                Request::Ntp(false),
            ] {
                assert!(!gated.allows(&request));
                assert!(gated.apply(&request).await.is_err());
            }
        }
        {
            let root = tempfile::tempdir().unwrap();
            let settings = fixture(root.path());
            let log = root.path().join("log");
            let systemctl = |active: &str| {
                format!(
                    "[ \"$1\" = is-active ] && {{ [ \"$2\" = {active} ] && echo active && exit 0; echo inactive; exit 3; }}; echo \"$*\" >> '{}'",
                    log.display()
                )
            };
            script(root.path(), "systemctl", &systemctl("ufw.service"));
            let refused = settings.apply(&Request::Firewall(true)).await.unwrap_err();
            assert!(refused.contains("ufw"), "{refused}");
            assert!(!log.exists(), "firewalld was enabled beside ufw");
            script(root.path(), "systemctl", &systemctl("none"));
            settings.apply(&Request::Firewall(true)).await.unwrap();
            assert_eq!(
                std::fs::read_to_string(&log).unwrap(),
                "enable --now firewalld.service\n"
            );
        }
        {
            let root = tempfile::tempdir().unwrap();
            let settings = fixture(root.path());
            let log = root.path().join("log");
            let joined = root.path().join("joined");
            let mode = root.path().join("mode");
            let retained = root.path().join("retained");
            std::fs::write(&mode, "credentials").unwrap();
            // A fake nmcli: Office is both a Wi-Fi network and a VPN; a failed
            // join to Cafe leaves a Cafe profile behind, as nmcli does.
            script(
                root.path(),
                "nmcli",
                &format!(
                    r#"case "$*" in
"-t -f NETWORKING general") echo enabled;;
"-t -f WIFI radio") echo enabled;;
"-t -f DEVICE,TYPE,STATE,CONNECTION device status") echo 'wlan0:wifi:connected:Home';;
"-t -f NAME,UUID,TYPE,ACTIVE connection show")
  echo 'Home:aaaa-home:802-11-wireless:yes'
  echo 'Office:aaaa-wifi:802-11-wireless:no'
  echo 'Office:aaaa-vpn:vpn:no'
  [ -e '{retained}' ] && echo 'Other:aaaa-retained:802-11-wireless:no'; true;;
*"device wifi list"*) printf '*:Home:80:WPA2
 :Office:60:WPA2
 :Cafe:50:WPA2
 :Other:50:WPA2
';;
*"device show wlan0") printf 'IP4.ADDRESS[1]:192.168.2.40/24
IP4.DNS[1]:192.168.2.1
IP4.DNS[2]:fd00::1
';;
*"connection show id Home") printf 'connection.zone:--
connection.metered:yes
ipv4.dns:
ipv6.dns:
ipv4.method:auto
';;
*"device wifi connect"*)
  for name do :; done
  echo "$name" > '{joined}'
  echo "$*" >> '{log}'
  if [ "$(cat '{mode}')" = credentials ]; then
    echo 'Error: Connection activation failed: Secrets were required, but not provided.' >&2
  else
    echo 'Error: Connection activation failed: IP configuration could not be reserved (no available address, timeout, etc.).' >&2
  fi
  exit 4;;
"--get-values connection.uuid connection show id "$(cat '{joined}' 2>/dev/null))
  if [ "$(cat '{mode}')" = credentials ]; then echo aaaa-new; else echo aaaa-retained; fi;;
"connection modify uuid aaaa-retained connection.id Other")
  touch '{retained}'; echo "$*" >> '{log}';;
*) echo "$*" >> '{log}';;
esac"#,
                    joined = joined.display(),
                    mode = mode.display(),
                    retained = retained.display(),
                    log = log.display()
                ),
            );
            assert!(
                settings.network().await.interfaces.iter().any(
                    |i| i.connection == "Home" && i.profile.as_ref().is_some_and(|p| p.metered)
                )
            );
            let network = settings.control_network(false).await.unwrap();
            assert!(network.access_points.iter().any(|point| {
                point.ssid == "Office" && point.saved && point.secure && !point.active
            }));
            assert!(
                network
                    .access_points
                    .iter()
                    .any(|point| { point.ssid == "Home" && point.active })
            );
            settings
                .apply(&Request::Forget("Office".into(), WifiSecurity::Personal))
                .await
                .unwrap_err();
            let wrong = Secret("wrong-key".into());
            assert!(
                settings
                    .apply(&Request::WifiJoin {
                        ssid: "Cafe".into(),
                        password: Some(wrong),
                        hidden: false,
                        enterprise: None,
                        wpa3: false,
                        security: Some(WifiSecurity::Personal),
                    })
                    .await
                    .is_err()
            );
            std::fs::write(&mode, "dhcp").unwrap();
            let error = settings
                .apply(&Request::WifiJoin {
                    ssid: "Other".into(),
                    password: Some(Secret("valid-key".into())),
                    hidden: false,
                    enterprise: None,
                    wpa3: false,
                    security: Some(WifiSecurity::Personal),
                })
                .await
                .unwrap_err();
            assert_eq!(error, wifi_address_error());
            settings
                .apply(&Request::WifiJoin {
                    ssid: "Other".into(),
                    password: None,
                    hidden: false,
                    enterprise: None,
                    wpa3: false,
                    security: Some(WifiSecurity::Personal),
                })
                .await
                .unwrap();
            settings
                .apply(&Request::Ipv4 {
                    connection: "Home".into(),
                    manual: Some(ManualIpv4 {
                        address: "192.168.2.50/24".into(),
                        gateway: "192.168.2.1".into(),
                    }),
                })
                .await
                .unwrap();
            for metered in [Some(false), Some(true), None] {
                settings
                    .apply(&Request::Metered {
                        connection: "Home".into(),
                        metered,
                    })
                    .await
                    .unwrap();
            }
            let log = std::fs::read_to_string(&log).unwrap();
            let lines: Vec<&str> = log.lines().filter(|l| !l.starts_with("-t ")).collect();
            let log = lines.join("\n");
            for value in ["no", "yes", "unknown"] {
                assert!(
                    lines.contains(&format!("connection modify id Home connection.metered {value}").as_str()),
                    "{log}"
                );
            }
            assert!(!lines.contains(&"connection delete uuid aaaa-wifi"), "{log}");
            assert_eq!(
                lines
                    .iter()
                    .filter(|line| **line == "connection delete uuid aaaa-new")
                    .count(),
                1,
                "{log}",
            );
            assert!(
                lines.contains(&"connection modify uuid aaaa-retained connection.id Other"),
                "{log}"
            );
            assert!(!log.contains("delete uuid aaaa-retained"), "{log}");
            assert!(
                lines.contains(&"--wait 90 connection up uuid aaaa-retained"),
                "{log}"
            );
            assert!(
                !log.contains("aaaa-vpn") && !log.contains("delete id"),
                "{log}"
            );
            assert!(
                lines.contains(&"connection modify id Home ipv4.method manual ipv4.addresses 192.168.2.50/24 ipv4.gateway 192.168.2.1 ipv4.dns 192.168.2.1"),
                "{log}"
            );
        }
        {
            let root = tempfile::tempdir().unwrap();
            let settings = fixture(root.path());
            let log = root.path().join("log");
            script(
                root.path(),
                "nmcli",
                &format!(
                    r#"case "$*" in
"-t -f NETWORKING general") echo enabled;;
"-t -f WIFI radio") echo enabled;;
"-t -f DEVICE,TYPE,STATE,CONNECTION device status") echo 'wlan0:wifi:connected:Home';;
"-t -f NAME,UUID,TYPE,ACTIVE connection show")
  echo 'Home:aaaa-home:802-11-wireless:yes'
  echo 'Campus:aaaa-old:802-11-wireless:no';;
*"device wifi list"*) printf '*:Home:80:WPA2
 :Campus:60:WPA2 802.1X
';;
-t*) ;;
*"connection up"*)
  credentials=$(cat) || exit 1
  case "$credentials" in
    '802-1x.identity:alice
802-1x.password:wrong') result=4;;
    '802-1x.identity:alice
802-1x.password:secret') result=0;;
    *) exit 1;;
  esac
  echo "$*" >> '{log}'
  if [ "$result" = 4 ]; then
    echo 'Error: Connection activation failed: Secrets were required' >&2
  fi
  exit "$result";;
*) echo "$*" >> '{log}';;
esac"#,
                    log = log.display()
                ),
            );
            let join = |password: &str, server: ServerCheck| Request::WifiJoin {
                ssid: "Campus".into(),
                password: Some(Secret(password.into())),
                hidden: false,
                wpa3: false,
                security: Some(WifiSecurity::Enterprise),
                enterprise: Some(Enterprise {
                    identity: "alice".into(),
                    server,
                    ..Enterprise::default()
                }),
            };
            let campus = || ServerCheck::Domain("radius.example.org".into());
            for refused in [
                join("line\nbreak", campus()),
                join("secret", ServerCheck::Domain(String::new())),
                join(
                    "secret",
                    ServerCheck::Authority {
                        file: "ca.pem".into(),
                        domain: String::new(),
                    },
                ),
            ] {
                assert!(settings.apply(&refused).await.is_err());
            }
            assert!(!log.exists(), "a refused form changed a profile");
            let error = settings.apply(&join("wrong", campus())).await.unwrap_err();
            assert_eq!(error, tr("shell-the-password-is-incorrect"));
            settings.apply(&join("secret", campus())).await.unwrap();
            let log = std::fs::read_to_string(&log).unwrap();
            let lines: Vec<&str> = log.lines().collect();
            let adds: Vec<&&str> = lines
                .iter()
                .filter(|l| l.starts_with("connection add"))
                .collect();
            assert_eq!(adds.len(), 2, "{log}");
            assert!(
                adds.iter().all(|add| add.contains(
                    "802-1x.system-ca-certs yes 802-1x.domain-suffix-match radius.example.org"
                )),
                "{log}"
            );
            assert_eq!(
                lines.iter().filter(|l| l.contains("connection up")).count(),
                2,
                "{log}"
            );
            // The saved profile is never deleted; only the failed attempt is.
            assert!(!log.contains("aaaa-old"), "{log}");
            assert_eq!(
                lines
                    .iter()
                    .filter(|l| l.starts_with("connection delete"))
                    .count(),
                1,
                "{log}"
            );
        }
        {
            let root = tempfile::tempdir().unwrap();
            let settings = fixture(root.path());
            let log = root.path().join("log");
            let secrets = root.path().join("secrets");
            script(
                root.path(),
                "nmcli",
                &format!(
                    r#"case "$*" in
"-t -f NETWORKING general") echo enabled;;
"-t -f WIFI radio") echo enabled;;
"-t -f DEVICE,TYPE,STATE,CONNECTION device status") echo 'wlan0:wifi:disconnected:';;
-t*) ;;
*"connection up"*) cat >> '{secrets}'; echo "$*" >> '{log}';;
*) echo "$*" >> '{log}';;
esac"#,
                    log = log.display(),
                    secrets = secrets.display(),
                ),
            );
            let hidden =
                |password: &str, wpa3: bool, enterprise: Option<Enterprise>| Request::WifiJoin {
                    ssid: "Lab".into(),
                    password: Some(Secret(password.into())),
                    hidden: true,
                    enterprise,
                    wpa3,
                    security: None,
                };
            assert!(settings.apply(&hidden("short", true, None)).await.is_err());
            assert!(!log.exists(), "a refused form changed a profile");
            settings
                .apply(&hidden("correct horse", true, None))
                .await
                .unwrap();
            settings
                .apply(&hidden(
                    "secret",
                    false,
                    Some(Enterprise {
                        identity: "alice".into(),
                        server: ServerCheck::Domain("radius.example.org".into()),
                        ..Enterprise::default()
                    }),
                ))
                .await
                .unwrap();
            let log = std::fs::read_to_string(&log).unwrap();
            let adds: Vec<&str> = log
                .lines()
                .filter(|l| l.starts_with("connection add"))
                .collect();
            assert_eq!(adds.len(), 2, "{log}");
            assert!(
                adds[0].ends_with("wifi-sec.key-mgmt sae 802-11-wireless.hidden yes"),
                "{log}"
            );
            assert!(!adds[0].contains("correct horse"), "{log}");
            assert!(
                adds[1].contains("wifi-sec.key-mgmt wpa-eap 802-1x.eap peap"),
                "{log}"
            );
            assert!(adds[1].ends_with("802-11-wireless.hidden yes"), "{log}");
            assert_eq!(
                std::fs::read_to_string(&secrets).unwrap(),
                "802-11-wireless-security.psk:correct horse\n802-1x.identity:alice\n802-1x.password:secret\n"
            );
        }
        for (password, security, add_fails) in [
            (None, None, false),
            (Some("correct horse"), Some("wpa-psk"), false),
            (None, None, true),
        ] {
            // Saved profiles stay as they are: two for the same SSID with
            // other security, and one whose name matches but whose SSID may
            // differ (without the bus, nmcli shows only names).
            let root = tempfile::tempdir().unwrap();
            let settings = fixture(root.path());
            let log = root.path().join("log");
            script(
                root.path(),
                "nmcli",
                &format!(
                    r#"case "$*" in
"-t -f NETWORKING general") echo enabled;;
"-t -f WIFI radio") echo enabled;;
"-t -f DEVICE,TYPE,STATE,CONNECTION device status") echo 'wlan0:wifi:disconnected:';;
"-t -f NAME,UUID,TYPE,ACTIVE connection show")
  echo 'Lab:aaaa-psk:802-11-wireless:no'
  echo 'Lab 1:aaaa-eap:802-11-wireless:no'
  echo 'Lab:aaaa-other-ssid:802-11-wireless:no';;
-t*) ;;
"connection add"*) echo "$*" >> '{log}'; [ {fail} = 0 ];;
*"connection up"*) cat > /dev/null; echo "$*" >> '{log}';;
*) echo "$*" >> '{log}';;
esac"#,
                    log = log.display(),
                    fail = u8::from(add_fails),
                ),
            );
            let result = settings
                .apply(&Request::WifiJoin {
                    ssid: "Lab".into(),
                    password: password.map(|p| Secret(p.into())),
                    hidden: true,
                    enterprise: None,
                    wpa3: false,
                    security: None,
                })
                .await;
            let log = std::fs::read_to_string(&log).unwrap();
            assert!(!log.contains("aaaa-"), "a saved profile was touched: {log}");
            let lines: Vec<&str> = log.lines().collect();
            let add = lines[0];
            let uuid = add
                .split(' ')
                .skip_while(|word| *word != "connection.uuid")
                .nth(1)
                .unwrap();
            if add_fails {
                assert!(result.is_err());
                // A profile whose creation reported failure may still exist.
                assert_eq!(
                    lines[1..],
                    [format!("connection delete uuid {uuid}").as_str()],
                    "{log}"
                );
                continue;
            }
            result.unwrap();
            let [add, up] = lines[..] else {
                panic!("{log}");
            };
            assert!(add.starts_with("connection add type wifi"), "{log}");
            assert!(add.ends_with("802-11-wireless.hidden yes"), "{log}");
            match security {
                Some(key_mgmt) => assert!(
                    add.contains(&format!("wifi-sec.key-mgmt {key_mgmt}")),
                    "{log}"
                ),
                None => assert!(!add.contains("wifi-sec"), "{log}"),
            }
            assert!(up.contains(&format!("connection up uuid {uuid} ")), "{log}");
        }
        {
            let root = tempfile::tempdir().unwrap();
            let settings = fixture(root.path());
            let log = root.path().join("log");
            script(
                root.path(),
                "pactl",
                &format!(
                    "case \"$1\" in get-sink-volume) echo 'Volume: front-left: 42598 /  65% / -11.23 dB,   front-right: 42598 /  65% / -11.23 dB';; get-sink-mute) echo 'Mute: no';; get-source-volume) echo 'Volume: mono: 32768 /  50% / -18.06 dB';; get-source-mute) echo 'Mute: yes';; --format=json) echo '[{{\"index\":2,\"name\":\"out\",\"description\":\"Speakers\",\"properties\":{{}}}}]';; get-default-sink) echo out;; get-default-source) exit 1;; *) echo \"$*\" >> '{}';; esac",
                    log.display()
                ),
            );
            let sound = settings.sound().await;
            assert_eq!(
                sound.output,
                Some(Level {
                    percent: 65,
                    muted: false
                })
            );
            assert_eq!(
                sound.input,
                Some(Level {
                    percent: 50,
                    muted: true
                })
            );
            assert!(sound.error.is_none());
            let devices = sound.devices.expect("pactl lists the devices");
            assert!(
                devices
                    .nodes
                    .iter()
                    .any(|d| devices.selected(d) && d.label == "Speakers")
            );
            settings.apply(&Request::OutputVolume(30)).await.unwrap();
            settings.apply(&Request::InputMute(false)).await.unwrap();
            assert_eq!(
                std::fs::read_to_string(&log).unwrap(),
                "set-sink-volume @DEFAULT_SINK@ 30%\nset-source-mute @DEFAULT_SOURCE@ 0\n"
            );
        }
    }

    #[tokio::test]
    async fn adding_a_printer_refuses_to_replace_a_print_queue() {
        let root = tempfile::tempdir().unwrap();
        let settings = fixture(root.path());
        let request = Request::PrinterAdd(Discovered {
            name: "Office Printer".into(),
            uri: "ipp://second.local/ipp/print".into(),
            unsupported: false,
            driver: None,
        });

        script(
            root.path(),
            "lpstat",
            "case \"$3\" in -a) echo 'office_printer not accepting requests';; -l) echo 'office_printer permanent';; esac",
        );
        assert_eq!(
            settings.apply(&request).await.unwrap_err(),
            tr("shell-that-print-queue-already-exists")
        );
        assert_eq!(
            settings.available_printer_queue("Warehouse").await.unwrap(),
            ("Warehouse".to_owned(), false)
        );

        script(
            root.path(),
            "lpstat",
            "case \"$3\" in -l) echo 'office_printer network';; esac",
        );
        assert_eq!(
            settings
                .available_printer_queue("Office_Printer")
                .await
                .unwrap(),
            ("Office_Printer_Manual".to_owned(), false)
        );

        script(
            root.path(),
            "lpstat",
            "case \"$3\" in -a) echo 'office_printer_manual accepting requests';; -l) printf '%s\\n' 'office_printer network' 'office_printer_manual permanent';; esac",
        );
        assert_eq!(
            settings.apply(&request).await.unwrap_err(),
            tr("shell-that-print-queue-already-exists")
        );

        script(
            root.path(),
            "lpstat",
            "if [ \"$3\" = -a ]; then echo 'lpstat: No destinations added.' >&2; exit 1; fi",
        );
        assert_eq!(
            settings
                .available_printer_queue("Office_Printer")
                .await
                .unwrap(),
            ("Office_Printer".to_owned(), true)
        );

        script(
            root.path(),
            "lpstat",
            "echo 'lpstat: Connection refused' >&2; exit 1",
        );
        assert_eq!(
            settings.apply(&request).await.unwrap_err(),
            tr("shell-could-not-check-existing-print-queues")
        );
    }

    fn fixture(root: &std::path::Path) -> SystemSettings {
        SystemSettings {
            controls: SystemControls::fixture(root),
            demo: false,
            writes_allowed: true,
            enzimos: std::sync::Arc::new(BackendCell::absent()),
        }
    }

    #[test]
    fn a_service_waiting_for_its_next_attempt_does_not_hold_updates() {
        assert!(unit_working("activating", "start"));
        assert!(unit_working("active", "running"));
        assert!(!unit_working("activating", "auto-restart"));
        assert!(!unit_working("active", "exited"));
    }

    fn script(root: &std::path::Path, name: &str, body: &str) {
        let path = root.join(name);
        crate::test_files::write_executable(&path, format!("#!/bin/sh\n{body}\n"), 0o700);
    }
}
