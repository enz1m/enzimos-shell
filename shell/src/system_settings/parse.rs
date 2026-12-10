use super::*;
use enzui_shell::i18n::tr;

pub(super) fn terse_fields(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(next) = chars.next() {
                    fields
                        .last_mut()
                        .expect("the parser starts with a field and never removes fields")
                        .push(next);
                }
            }
            ':' => fields.push(String::new()),
            c => fields
                .last_mut()
                .expect("the parser starts with a field and never removes fields")
                .push(c),
        }
    }
    fields
}

pub(super) fn level(text: &str) -> Option<Level> {
    let value: f32 = text
        .strip_prefix("Volume:")?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    if !value.is_finite() || !(0.0..=2.0).contains(&value) {
        return None;
    }
    Some(Level {
        percent: (value * 100.0).round().clamp(0.0, 100.0) as u8,
        muted: text.contains("[MUTED]"),
    })
}

/// A level from `pactl get-sink-volume` and `pactl get-sink-mute`.
pub(super) fn playback_streams(json: &str) -> Option<Vec<PlaybackStream>> {
    let list: Vec<serde_json::Value> = serde_json::from_str(json).ok()?;
    Some(
        list.into_iter()
            .filter_map(|entry| {
                let index = u32::try_from(entry["index"].as_u64()?).ok()?;
                let client = match &entry["client"] {
                    serde_json::Value::String(value) => value.parse::<u32>().ok(),
                    value => value.as_u64().and_then(|id| u32::try_from(id).ok()),
                }?;
                let name = entry["properties"]["application.name"]
                    .as_str()
                    .or_else(|| entry["properties"]["media.name"].as_str())?
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(80)
                    .collect::<String>();
                if name.trim().is_empty() {
                    return None;
                }
                let volume = entry["volume"]
                    .as_object()?
                    .values()
                    .filter_map(|channel| channel["value"].as_u64())
                    .max()?;
                let percent = ((volume.min(65536) * 100 + 32768) / 65536) as u8;
                let muted = entry["mute"].as_bool()?;
                Some(PlaybackStream {
                    index,
                    client,
                    name,
                    level: Level { percent, muted },
                })
            })
            .take(64)
            .collect(),
    )
}

pub(super) fn pulse_level(volume: &str, mute: &str) -> Option<Level> {
    let (percent, muted) = crate::audio_devices::pulse_level(volume, mute)?;
    Some(Level { percent, muted })
}

pub(super) fn interfaces(text: &str) -> Vec<Interface> {
    text.lines()
        .filter_map(|line| {
            let fields = terse_fields(line);
            let [device, kind, state, connection] = fields.as_slice() else {
                return None;
            };
            let kind = match kind.as_str() {
                "ethernet" => InterfaceKind::Ethernet,
                "wifi" => InterfaceKind::Wifi,
                "wireguard" | "tun" | "vpn" => InterfaceKind::Vpn,
                _ => return None,
            };
            if state == "unmanaged"
                || (kind == InterfaceKind::Ethernet && device.starts_with("veth"))
            {
                return None;
            }
            let state = match state.split_whitespace().next().unwrap_or_default() {
                "connected" => LinkState::Connected,
                "connecting" => LinkState::Connecting,
                "disconnected" => LinkState::Disconnected,
                _ => LinkState::Unavailable,
            };
            Some(Interface {
                device: device.clone(),
                kind,
                state,
                connection: connection.clone(),
                connection_uuid: String::new(),
                details: None,
                profile: None,
            })
        })
        .take(16)
        .collect()
}

pub(super) fn details(text: &str) -> Details {
    let mut details = Details::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.split('[').next().unwrap_or(key);
        let value = value.trim().to_owned();
        if value.is_empty() || value == "--" {
            continue;
        }
        match key {
            "GENERAL.HWADDR" => details.hardware = Some(value),
            // "yes", "no", either with " (guessed)", or "unknown" before NetworkManager decides.
            "GENERAL.METERED" => {
                details.metered = match value.split(' ').next() {
                    Some("yes" | "guess-yes") => Some(true),
                    Some("no" | "guess-no") => Some(false),
                    _ => None,
                };
            }
            "IP4.ADDRESS" if details.ipv4.is_none() => details.ipv4 = Some(value),
            "IP4.GATEWAY" => details.gateway = Some(value),
            "IP4.DNS" if details.dns.len() < 3 => details.dns.push(value),
            "IP6.ADDRESS" if details.ipv6.is_none() && !value.starts_with("fe80") => {
                details.ipv6 = Some(value);
            }
            _ => {}
        }
    }
    details
}

pub(super) fn access_points(text: &str, saved: &[String]) -> Vec<AccessPoint> {
    let mut points: Vec<AccessPoint> = Vec::new();
    for line in text.lines() {
        let fields = terse_fields(line);
        let [in_use, ssid, signal, security] = fields.as_slice() else {
            continue;
        };
        if ssid.is_empty() || ssid.len() > 64 {
            continue;
        }
        let point = AccessPoint {
            ssid: ssid.clone(),
            signal: signal.parse::<u8>().unwrap_or(0).min(100),
            secure: !security.trim().is_empty() && security != "--",
            enterprise: security.contains("802.1X"),
            active: in_use == "*",
            saved: saved.iter().any(|name| name == ssid),
        };
        match points.iter_mut().find(|p| p.ssid == point.ssid) {
            Some(existing) => {
                existing.active |= point.active;
                existing.saved |= point.saved;
                existing.secure |= point.secure;
                existing.enterprise |= point.enterprise;
                existing.signal = existing.signal.max(point.signal);
            }
            None => points.push(point),
        }
    }
    points.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then(b.saved.cmp(&a.saved))
            .then(b.signal.cmp(&a.signal))
            .then_with(|| natural_key(&a.ssid).cmp(&natural_key(&b.ssid)))
    });
    points
}

pub(super) fn natural_key(name: &str) -> Vec<(String, u64)> {
    let mut key = Vec::new();
    let mut text = String::new();
    let mut digits = String::new();
    for c in name.chars().chain(std::iter::once('\0')) {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        if !digits.is_empty() {
            key.push((
                std::mem::take(&mut text),
                digits.parse().unwrap_or(u64::MAX),
            ));
            digits.clear();
        }
        text.extend(c.to_lowercase());
    }
    key.push((text, 0));
    key
}

pub(super) fn connections(text: &str) -> Vec<SavedConnection> {
    let mut connections: Vec<SavedConnection> = text
        .lines()
        .filter_map(|line| {
            let fields = terse_fields(line);
            let [name, uuid, kind, active] = fields.as_slice() else {
                return None;
            };
            let kind = match kind.as_str() {
                "802-11-wireless" => ConnectionKind::Wifi,
                "vpn" | "wireguard" => ConnectionKind::Vpn,
                _ => return None,
            };
            Some(SavedConnection {
                name: name.clone(),
                kind,
                active: active == "yes",
                uuid: uuid.clone(),
                ssid: None,
                vpn: None,
            })
        })
        .take(256)
        .collect();
    connections.sort_by_cached_key(|c| (!c.active, natural_key(&c.name)));
    connections
}

// Parses NetworkManager connection type, VPN service, route-all and metering settings.
pub(super) fn vpn(text: &str) -> Vpn {
    let mut vpn = Vpn {
        service: VpnService::Other,
        route_all: true,
        metered: false,
        split_by_peers: false,
        sign_in: None,
    };
    let mut data = std::collections::HashMap::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        match (key, value.trim()) {
            ("connection.type", "wireguard") => vpn.service = VpnService::WireGuard,
            ("vpn.service-type", service) if service.ends_with(".openvpn") => {
                vpn.service = VpnService::OpenVpn;
            }
            ("vpn.service-type", service) if service.ends_with(".openconnect") => {
                vpn.service = VpnService::OpenConnect;
            }
            ("vpn.service-type", service) if service.ends_with(".vpnc") => {
                vpn.service = VpnService::Vpnc;
            }
            ("vpn.service-type", service) if service.ends_with(".l2tp") => {
                vpn.service = VpnService::L2tp;
            }
            ("vpn.service-type", service) if service.ends_with(".strongswan") => {
                vpn.service = VpnService::Ikev2;
            }
            ("vpn.service-type", service) if service.ends_with(".pptp") => {
                vpn.service = VpnService::Pptp;
            }
            ("ipv4.never-default", value) => vpn.route_all = value != "yes",
            ("connection.metered", value) => vpn.metered = matches!(value, "yes" | "guess-yes"),
            ("vpn.data", value) => data = vpn_data_items(value),
            _ => {}
        }
    }
    if vpn.service == VpnService::OpenVpn
        && matches!(
            data.get("connection-type").map(String::as_str),
            Some("password" | "password-tls")
        )
    {
        vpn.sign_in = Some(
            data.get("username")
                .filter(|name| !name.is_empty())
                .cloned(),
        );
    }
    vpn
}

// nmcli escapes commas within vpn.data values with a backslash.
fn vpn_data_items(text: &str) -> std::collections::HashMap<String, String> {
    let mut items = std::collections::HashMap::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    let push = |item: &str, items: &mut std::collections::HashMap<String, String>| {
        if let Some((key, value)) = item.split_once(" = ") {
            items.insert(key.trim().to_owned(), value.trim().to_owned());
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            ',' => {
                push(&current, &mut items);
                current.clear();
            }
            _ => current.push(c),
        }
    }
    push(&current, &mut items);
    items
}

/// A sign-in name NetworkManager can store in a VPN profile's data.
#[must_use]
pub fn valid_vpn_username(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name.chars().count() <= 128
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, ',' | '=' | '\\'))
}

// Default WireGuard routes require peer-routes and an allowed 0.0.0.0/0 or ::/0 peer.
/// [`vpn`] for each connection in one `nmcli -t connection show` of several
/// (blocks start at `connection.uuid`), keyed by UUID; a WireGuard block's
/// peers and peer routes give its split routing as [`wireguard_routes_all`].
pub(super) fn vpns(text: &str) -> std::collections::HashMap<String, Vpn> {
    let mut found = std::collections::HashMap::new();
    let mut blocks: Vec<Vec<&str>> = Vec::new();
    for line in text.lines() {
        if line.starts_with("connection.uuid:") {
            blocks.push(Vec::new());
        }
        if let Some(block) = blocks.last_mut() {
            block.push(line);
        }
    }
    for block in blocks {
        let field = |name: &str| {
            block
                .iter()
                .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
                .map(str::trim)
        };
        let Some(uuid) = field("connection.uuid").filter(|uuid| !uuid.is_empty()) else {
            continue;
        };
        let mut details = vpn(&block.join("\n"));
        if details.service == VpnService::WireGuard {
            let peers = format!(
                "{}\n{}",
                field("wireguard.peers").unwrap_or_default(),
                field("wireguard.peer-routes").unwrap_or_default()
            );
            let routes_all = wireguard_routes_all(&peers);
            details.split_by_peers = !routes_all;
            details.route_all &= routes_all;
        }
        found.insert(uuid.to_owned(), details);
    }
    found
}

pub(super) fn wireguard_routes_all(text: &str) -> bool {
    let mut lines = text.lines();
    let peers = lines.next().unwrap_or_default();
    let peer_routes = lines.next().map(str::trim) != Some("no");
    let default = peers
        .split_whitespace()
        .filter_map(|field| field.strip_prefix("allowed-ips="))
        .any(|ips| {
            ips.trim_end_matches(',')
                .split(';')
                .any(|ip| matches!(ip.trim(), "0.0.0.0/0" | "::/0"))
        });
    peer_routes && default
}

pub(super) fn adapter(text: &str) -> Option<Adapter> {
    let mut adapter = Adapter {
        name: String::new(),
        powered: false,
        discoverable: false,
    };
    let mut found = false;
    for line in text.lines() {
        let Some((key, value)) = line.trim().split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key {
            "Alias" => adapter.name = value.chars().take(64).collect(),
            "Name" if adapter.name.is_empty() => adapter.name = value.chars().take(64).collect(),
            "Powered" => {
                found = true;
                adapter.powered = value == "yes";
            }
            "Discoverable" => adapter.discoverable = value == "yes",
            _ => {}
        }
    }
    found.then_some(adapter)
}

pub(super) fn valid_bluetooth_address(address: &str) -> bool {
    address.len() == 17 && address.bytes().all(|b| b.is_ascii_hexdigit() || b == b':')
}

pub(super) fn device_lines(text: &str) -> Vec<(String, String)> {
    let mut seen = std::collections::HashSet::new();
    text.lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("Device ")?;
            let (address, name) = rest.split_once(' ').unwrap_or((rest, ""));
            (valid_bluetooth_address(address) && seen.insert(address.to_owned()))
                .then(|| (address.to_owned(), name.trim().chars().take(64).collect()))
        })
        .collect()
}

pub(super) fn device_icon_name(icon: &str) -> DeviceKind {
    match icon.trim() {
        i if i.starts_with("audio-head") => DeviceKind::Headphones,
        i if i.starts_with("audio") => DeviceKind::Speaker,
        "input-keyboard" => DeviceKind::Keyboard,
        "input-mouse" | "input-tablet" => DeviceKind::Mouse,
        "input-gaming" => DeviceKind::Gamepad,
        "phone" => DeviceKind::Phone,
        "computer" => DeviceKind::Computer,
        _ => DeviceKind::Other,
    }
}

pub(super) fn device_icon(info: &str) -> DeviceKind {
    let icon = info
        .lines()
        .find_map(|line| line.trim().strip_prefix("Icon:"))
        .unwrap_or_default();
    device_icon_name(icon)
}

/// `bluetoothctl info`'s `Battery Percentage: 0x55 (85)`.
pub(super) fn device_battery(info: &str) -> Option<u8> {
    let value = info
        .lines()
        .find_map(|line| line.trim().strip_prefix("Battery Percentage:"))?;
    let decimal = value.split_once('(')?.1.strip_suffix(')')?;
    decimal.trim().parse().ok().filter(|percent| *percent <= 100)
}

/// The Bluetooth address of a UPower device: the serial of a HID device
/// the kernel reports (`hid-…-battery`), or a BlueZ object path in
/// `NativePath`. Upper case, colon separated.
pub(super) fn upower_bluetooth_address(serial: &str, native_path: &str) -> Option<String> {
    let serial = serial.trim();
    if valid_bluetooth_address(serial) {
        return Some(serial.to_ascii_uppercase());
    }
    let bluez = native_path.rsplit('/').next()?.strip_prefix("dev_");
    let hid = native_path
        .strip_prefix("hid-")
        .and_then(|rest| rest.strip_suffix("-battery"));
    let candidate = bluez.or(hid)?.replace('_', ":");
    valid_bluetooth_address(&candidate).then(|| candidate.to_ascii_uppercase())
}

pub(super) fn upower_battery(text: &str) -> Option<BatteryState> {
    let mut percent = None;
    let mut present = false;
    let mut state = String::new();
    let mut battery_kind = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == "battery" {
            battery_kind = true;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key {
            "present" | "is-present" => present = value == "yes",
            "state" => value.clone_into(&mut state),
            "percentage" => percent = value.trim_end_matches('%').parse::<f32>().ok(),
            _ => {}
        }
    }
    if !(present || battery_kind) {
        return None;
    }
    let percent = percent.filter(|p| (0.0..=100.0).contains(p))?.round() as u8;
    Some(BatteryState {
        percent,
        charging: matches!(
            state.as_str(),
            "charging" | "fully-charged" | "pending-charge"
        ),
        state: match state.as_str() {
            "charging" => tr("shell-charging"),
            "discharging" => tr("shell-on-battery"),
            "fully-charged" => tr("shell-fully-charged"),
            "pending-charge" => tr("shell-plugged-in-not-charging"),
            _ => tr("shell-battery"),
        }
        .into(),
        remaining: None,
    })
}

pub(super) fn busctl_string(text: &str) -> Option<String> {
    let value = text.trim().strip_prefix("s ")?.trim().trim_matches('"');
    (!value.is_empty()
        && value.len() <= 32
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    .then(|| value.to_owned())
}

pub(super) fn busctl_profiles(text: &str) -> Vec<String> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return Vec::new();
    };
    value["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|profile| profile["Profile"]["data"].as_str())
        .filter(|name| name.len() <= 32)
        .map(str::to_owned)
        .take(8)
        .collect()
}

pub(super) fn printers(status: &str, default: &str) -> Vec<Printer> {
    use crate::cups_admin::QueueState;
    let default = default
        .lines()
        .find_map(|line| line.strip_prefix("system default destination:"))
        .map(|name| name.trim().to_owned());
    crate::cups_admin::queues(status)
        .into_iter()
        .map(|queue| Printer {
            default: default.as_deref() == Some(queue.name.as_str()),
            name: queue.name,
            alert: queue.alert,
            state: match queue.state {
                QueueState::Idle => PrinterState::Idle,
                QueueState::Printing => PrinterState::Printing,
                QueueState::Pausing => PrinterState::Pausing,
                QueueState::Paused => PrinterState::Paused,
                QueueState::Offline => PrinterState::Offline,
                QueueState::Stopped => PrinterState::Stopped,
            },
        })
        .collect()
}

pub(super) fn clock(text: &str) -> Clock {
    let mut clock = Clock::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let yes = value == "yes";
        match key {
            "Timezone" => clock.timezone = Some(value.chars().take(64).collect()),
            "NTP" => clock.ntp = Some(yes),
            "CanNTP" => clock.can_ntp = yes,
            "NTPSynchronized" => clock.synchronized = Some(yes),
            "LocalRTC" => clock.local_rtc = yes,
            _ => {}
        }
    }
    clock
}

pub(super) fn os_release(text: &str) -> Option<String> {
    let mut name = None;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        match key {
            "PRETTY_NAME" => return Some(value.chars().take(64).collect()),
            "NAME" => name = Some(value.chars().take(64).collect()),
            _ => {}
        }
    }
    name
}

pub(super) fn os_build(text: &str) -> Option<String> {
    ["VERSION_ID", "BUILD_ID"].into_iter().find_map(|key| {
        text.lines()
            .filter_map(|line| line.split_once('='))
            .find_map(|(name, value)| {
                let value = value.trim().trim_matches(['\'', '"']);
                (name == key && !value.is_empty())
                    .then(|| value.chars().filter(|c| !c.is_control()).take(64).collect())
            })
    })
}

#[test]
fn reads_build_metadata_from_the_installed_os() {
    assert_eq!(
        os_build("PRETTY_NAME=\"enzimOS\"\nBUILD_ID=rolling\n").as_deref(),
        Some("rolling")
    );
    assert_eq!(
        os_build("BUILD_ID=rolling\nVERSION_ID='alpha-2'\n").as_deref(),
        Some("alpha-2")
    );
}

pub(super) fn cpu_model(text: &str) -> Option<String> {
    let model = text
        .lines()
        .find_map(|line| {
            line.strip_prefix("model name")
                .or_else(|| line.strip_prefix("Model"))
        })?
        .split_once(':')?
        .1
        .trim();
    Some(
        model
            .replace("(R)", "")
            .replace("(TM)", "")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    )
}

pub(super) fn memory_kib(text: &str) -> Option<u64> {
    text.lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

pub(super) fn gpus(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let quoted: Vec<&str> = line.split('"').skip(1).step_by(2).collect();
            let vendor = quoted
                .get(1)?
                .replace(" Corporation", "")
                .replace(", Inc.", "");
            let device = quoted.get(2)?;
            let device = device
                .split_once('[')
                .map_or(*device, |(_, rest)| rest.trim_end_matches(']'));
            Some(format!("{vendor} {device}"))
        })
        .take(4)
        .collect()
}

/// The layouts and layout variants of an XKB rules list. A variant's code is
/// written `layout(variant)`, as in `us(intl)`.
pub fn xkb_layouts(text: &str) -> Vec<(String, String)> {
    let mut layouts = Vec::new();
    let mut section = "";
    for line in text.lines() {
        if let Some(header) = line.strip_prefix('!') {
            section = header.trim();
            continue;
        }
        let line = line.trim();
        let Some((code, name)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let name = name.trim();
        let (entry, name) = match (section, name.split_once(": ")) {
            ("layout", _) => (code.to_owned(), name),
            ("variant", Some((layout, name))) => (format!("{layout}({code})"), name),
            _ => continue,
        };
        if super::valid_layout_entry(&entry) {
            layouts.push((entry, name.to_owned()));
        }
    }
    layouts.truncate(4096);
    layouts
}

pub(super) fn profile(text: &str) -> Profile {
    let mut profile = Profile::default();
    let mut manual = Vec::new();
    let mut security = Vec::new();
    let list = |value: &str, limit: usize| -> Vec<String> {
        value
            .split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty() && *v != "--")
            .map(str::to_owned)
            .take(limit)
            .collect()
    };
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if key.starts_with("802-1x.") {
            security.push((key, value));
            continue;
        }
        match key {
            "ipv6.method" => profile.ipv6.method = super::ipv6::Ipv6Method::from_nm(value),
            "ipv6.addresses" => profile.ipv6.addresses = list(value, super::ipv6::MAX_ADDRESSES),
            "ipv6.gateway" if value != "--" => value.clone_into(&mut profile.ipv6.gateway),
            "connection.metered" => {
                profile.metered = value == "yes";
                profile.metered_automatic = !matches!(value, "yes" | "no");
            }
            "connection.zone" => profile.trusted = trusted_zone(value),
            "802-11-wireless.ssid" if !value.is_empty() && value != "--" => {
                profile.ssid = terse_fields(line).get(1).cloned();
            }
            "ipv4.method" if value == "manual" => {
                profile.ipv4.get_or_insert_default();
            }
            "ipv4.addresses" | "ipv4.gateway" => manual.push((
                key == "ipv4.gateway",
                value.split(',').next().unwrap_or("").trim().to_owned(),
            )),
            "ipv6.dns" => {
                profile.ipv6.dns = list(value, super::ipv6::MAX_DNS);
                profile.dns.extend(profile.ipv6.dns.iter().take(4).cloned());
            }
            "ipv4.dns" => profile.dns.extend(
                value
                    .split(',')
                    .map(str::trim)
                    .filter(|v| !v.is_empty() && *v != "--")
                    .map(str::to_owned)
                    .take(4),
            ),
            _ => {}
        }
    }
    profile.wired_security = super::wired_security::Wired8021x::from_fields(security);
    if let Some(ipv4) = profile.ipv4.as_mut() {
        for (gateway, value) in manual
            .into_iter()
            .filter(|(_, v)| !v.is_empty() && v != "--")
        {
            if gateway {
                ipv4.gateway = value;
            } else {
                ipv4.address = value;
            }
        }
    }
    profile
}

pub(super) fn discovered(text: &str) -> Vec<Discovered> {
    let mut found: Vec<Discovered> = Vec::new();
    for line in text.lines() {
        let Some((name, uri)) = line.split_once('\t') else {
            continue;
        };
        let uri = uri.trim();
        let Some(name) = crate::cups_admin::display_name(name) else {
            continue;
        };
        if !crate::cups_admin::valid_uri(uri) {
            continue;
        }
        if !found.iter().any(|d| d.name == name) {
            found.push(Discovered {
                name,
                uri: uri.to_owned(),
                driver: None,
                unsupported: false,
            });
        }
    }
    found.truncate(16);
    found
}

/// Printers CUPS's own backends found (`lpinfo -l -v`) that need a driver:
/// USB and plain network (JetDirect, LPD) printers. IPP printers are found
/// as driverless ones instead. Returns (name, uri, device id).
pub(super) fn legacy_devices(text: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut current: Option<(String, String, String)> = None;
    let flush = |device: Option<(String, String, String)>,
                 out: &mut Vec<(String, String, String)>| {
        if let Some((uri, name, id)) = device
            && crate::cups_admin::valid_device_uri(&uri)
            && !name.is_empty()
            && !out.iter().any(|(_, u, _)| *u == uri)
        {
            out.push((name, uri, id));
        }
    };
    for line in text.lines() {
        let line = line.trim();
        if let Some(uri) = line.strip_prefix("Device: uri = ") {
            flush(current.take(), &mut out);
            current = Some((uri.trim().to_owned(), String::new(), String::new()));
        } else if let Some(device) = current.as_mut() {
            if let Some(model) = line.strip_prefix("make-and-model = ") {
                device.1 = crate::cups_admin::display_name(model.trim()).unwrap_or_default();
            } else if let Some(id) = line.strip_prefix("device-id = ") {
                device.2 = id
                    .trim()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(512)
                    .collect();
            }
        }
    }
    flush(current, &mut out);
    out.truncate(16);
    out
}

/// The best driver among `lpinfo -m` lines (`name make-and-model`):
/// Gutenprint's full driver over its simplified one, then the first.
pub(super) fn best_driver(text: &str) -> Option<(String, String)> {
    let drivers: Vec<(String, String)> = text
        .lines()
        .filter_map(|line| line.trim().split_once(' '))
        .map(|(name, model)| (name.to_owned(), model.trim().to_owned()))
        .filter(|(name, _)| {
            !name.is_empty() && name.len() <= 256 && !name.contains(char::is_whitespace)
        })
        // Never the driverless pseudo-driver or raw queues here.
        .filter(|(name, _)| {
            name != "everywhere" && name != "raw" && !name.starts_with("driverless")
        })
        .collect();
    drivers
        .iter()
        .find(|(name, _)| name.ends_with("/expert"))
        .or_else(|| drivers.first())
        .cloned()
}

pub(super) fn valid_zone(zone: &str) -> bool {
    !zone.is_empty()
        && zone.len() <= 64
        && zone
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_+-".contains(&b))
        && !zone.contains("..")
}

#[cfg(test)]
mod playback_tests {
    use super::playback_streams;

    #[test]
    fn preserves_the_application_and_uses_the_loudest_channel() {
        let rows = playback_streams(
            r#"[
            {"index":3,"client":12,"mute":true,"properties":{"application.name":"Player"},
             "volume":{"left":{"value":16384},"right":{"value":32768}}},
            {"index":4,"client":"13","mute":false,"properties":{"application.name":"PipeWire player"},
             "volume":{"mono":{"value":65536}}},
            {"index":5,"client":null,"mute":false,"properties":{"application.name":"Internal"},
             "volume":{"mono":{"value":65536}}},
            {"index":6,"client":"n/a","mute":false,"properties":{"application.name":"Internal"},
             "volume":{"mono":{"value":65536}}}
        ]"#,
        )
        .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            (rows[0].index, rows[0].client, rows[0].name.as_str()),
            (3, 12, "Player")
        );
        assert_eq!((rows[0].level.percent, rows[0].level.muted), (50, true));
        assert_eq!(
            (rows[1].index, rows[1].client, rows[1].name.as_str()),
            (4, 13, "PipeWire player")
        );
    }

    #[test]
    fn access_points_keep_all_networks_and_prioritize_active_and_saved() {
        use std::fmt::Write as _;
        let mut lines = String::new();
        for i in 1..=60 {
            let signal = 30 + (i % 65);
            writeln!(lines, " :Net-{i:02}:{signal}:WPA2").unwrap();
        }
        lines.push_str("*:ActiveWeak:12:WPA2\n");
        lines.push_str(" :SavedWeak:8:WPA2\n");
        lines.push_str(" :SavedOther:15:WPA2\n");
        let saved = vec!["SavedWeak".to_owned(), "SavedOther".to_owned()];
        let points = super::access_points(&lines, &saved);
        assert_eq!(points.len(), 63);
        assert_eq!(points[0].ssid, "ActiveWeak");
        assert!(points[0].active);
        assert_eq!(points[1].ssid, "SavedOther");
        assert!(points[1].saved);
        assert_eq!(points[2].ssid, "SavedWeak");
        assert!(points[2].saved);
        assert!(points[3].signal >= points[4].signal);

        let network = super::Network {
            access_points: points,
            ..super::Network::default()
        };
        let (visible, hidden) = network.visible_access_points(8, None);
        assert_eq!(visible.len(), 11);
        assert_eq!(hidden, 52);
        assert_eq!(visible[0].ssid, "ActiveWeak");
        assert_eq!(visible[1].ssid, "SavedOther");
        assert_eq!(visible[2].ssid, "SavedWeak");
        let (quick, quick_hidden) = network.visible_access_points(5, None);
        assert_eq!(quick.len(), 8);
        assert_eq!(quick_hidden, 55);
    }

    #[test]
    fn device_lines_do_not_truncate_at_thirty_two() {
        use std::fmt::Write as _;
        let mut text = String::new();
        for i in 1..=40 {
            writeln!(text, "Device AA:BB:CC:DD:EE:{i:02X} Device {i:02}").unwrap();
        }
        let parsed = super::device_lines(&text);
        assert_eq!(parsed.len(), 40);
        assert_eq!(parsed[39].1, "Device 40");
    }
}

#[cfg(test)]
mod metered_tests {
    #[test]
    fn an_automatic_profile_keeps_the_device_guess_apart_from_an_explicit_choice() {
        let automatic = super::profile("connection.metered:unknown\n");
        assert!(automatic.metered_automatic && !automatic.metered);
        let explicit = super::profile("connection.metered:no\n");
        assert!(!explicit.metered_automatic && !explicit.metered);
        assert!(super::profile("connection.metered:yes\n").metered);
        for guess in ["guess-yes", "guess-no"] {
            let guessed = super::profile(&format!("connection.metered:{guess}\n"));
            assert!(guessed.metered_automatic && !guessed.metered, "{guess}");
        }
        assert_eq!(
            super::details("GENERAL.METERED:yes (guessed)\n").metered,
            Some(true)
        );
        assert_eq!(super::details("GENERAL.METERED:no\n").metered, Some(false));
        assert_eq!(
            super::details("GENERAL.METERED:no (guessed)\n").metered,
            Some(false)
        );
        assert_eq!(
            super::details("GENERAL.METERED:guess-yes\n").metered,
            Some(true)
        );
        assert_eq!(super::details("GENERAL.METERED:unknown\n").metered, None);
    }
}

#[cfg(test)]
mod ipv6_and_security_tests {
    use super::super::ipv6::Ipv6Method;
    use super::super::wired_security::{Eap, InnerAuth};
    use super::super::types::ServerCheck;

    #[test]
    fn a_wired_profile_reads_its_ipv6_and_8021x_settings() {
        // `nmcli -t -f … connection show` prints one unescaped field per line.
        let profile = super::profile(
            "connection.zone:work
ipv4.dns:192.168.1.1
ipv6.dns:2001:db8::53,2001:db8::54
ipv4.method:auto
ipv6.method:manual
ipv6.addresses:2001:db8::20/64, fd00::20/48
ipv6.gateway:fe80::1
802-1x.eap:peap
802-1x.identity:alice
802-1x.anonymous-identity:
802-1x.phase2-auth:mschapv2
802-1x.ca-cert:
802-1x.system-ca-certs:yes
802-1x.domain-suffix-match:radius.example.org
802-1x.client-cert:
802-1x.private-key:
",
        );
        assert!(profile.trusted);
        assert_eq!(profile.ipv6.method, Ipv6Method::Manual);
        assert_eq!(profile.ipv6.addresses, ["2001:db8::20/64", "fd00::20/48"]);
        assert_eq!(profile.ipv6.gateway, "fe80::1");
        assert_eq!(profile.ipv6.dns, ["2001:db8::53", "2001:db8::54"]);
        assert_eq!(profile.dns, ["192.168.1.1", "2001:db8::53", "2001:db8::54"]);
        let security = profile.wired_security.unwrap();
        assert_eq!(security.eap, Eap::Peap);
        assert_eq!(security.inner, InnerAuth::Mschapv2);
        assert_eq!(security.identity, "alice");
        assert_eq!(security.server, ServerCheck::Domain("radius.example.org".into()));
    }

    #[test]
    fn a_profile_without_those_sections_stays_automatic_and_unsecured() {
        let profile = super::profile("connection.zone:\nipv6.method:auto\nipv6.addresses:\nipv6.gateway:--\n");
        assert_eq!(profile.ipv6, super::super::ipv6::Ipv6::default());
        assert!(profile.wired_security.is_none());
        assert_eq!(super::profile("ipv6.method:disabled\n").ipv6.method, Ipv6Method::Disabled);
    }
}

#[cfg(test)]
mod bluetooth_battery_tests {
    #[test]
    fn battery_levels_are_read_from_bluetoothctl_and_upower_names() {
        assert_eq!(super::device_battery("\tIcon: input-keyboard\n\tBattery Percentage: 0x55 (85)\n"), Some(85));
        assert_eq!(super::device_battery("\tBattery Percentage: 0xff (255)\n"), None);
        assert_eq!(super::device_battery("\tIcon: audio-headset\n"), None);
        assert_eq!(
            super::upower_bluetooth_address("e4:17:d8:44:55:66", "hid-e4:17:d8:44:55:66-battery").as_deref(),
            Some("E4:17:D8:44:55:66")
        );
        assert_eq!(
            super::upower_bluetooth_address("", "hid-e4:17:d8:44:55:66-battery").as_deref(),
            Some("E4:17:D8:44:55:66")
        );
        assert_eq!(
            super::upower_bluetooth_address("", "/org/bluez/hci0/dev_AC_80_0A_11_22_33").as_deref(),
            Some("AC:80:0A:11:22:33")
        );
        assert_eq!(super::upower_bluetooth_address("", "BAT0"), None);
        assert_eq!(super::upower_bluetooth_address("1234", "hid-0003:046D:4082.0001-battery"), None);
    }
}
