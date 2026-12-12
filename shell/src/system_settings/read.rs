use super::*;
use enzui_shell::i18n::tr;

impl SystemSettings {
    pub(super) async fn sound(&self) -> Sound {
        let run = &self.controls;
        // PulseAudio without PipeWire's tools: `pactl` for the levels and devices.
        if run.tool("wpctl").is_none() && run.tool("pactl").is_some() {
            let level = |kind: &'static str, target: &'static str| async move {
                let (volume_verb, mute_verb) =
                    (format!("get-{kind}-volume"), format!("get-{kind}-mute"));
                let (volume_args, mute_args) =
                    ([volume_verb.as_str(), target], [mute_verb.as_str(), target]);
                let (volume, mute) =
                    tokio::join!(run.run("pactl", &volume_args), run.run("pactl", &mute_args),);
                parse::pulse_level(&volume.ok()?, &mute.ok()?)
            };
            let (output, input, devices, playback) = tokio::join!(
                level("sink", "@DEFAULT_SINK@"),
                level("source", "@DEFAULT_SOURCE@"),
                run.audio_devices(),
                self.playback_streams(),
            );
            return Sound {
                error: output
                    .is_none()
                    .then(|| tr("shell-no-audio-output-is-available").into()),
                output,
                input,
                devices: devices.ok(),
                microphone_cleanup: None,
                playback,
            };
        }
        let (output, input, devices, microphone_cleanup, playback) = tokio::join!(
            run.run("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"]),
            run.run("wpctl", &["get-volume", "@DEFAULT_AUDIO_SOURCE@"]),
            run.audio_devices(),
            self.microphone_cleanup(),
            self.playback_streams(),
        );
        let error = match (&output, run.tool("wpctl")) {
            (_, None) => Some(tr("shell-pipewire-s-wpctl-is-not-installed").into()),
            (Err(_), _) => Some(tr("shell-no-audio-output-is-available").into()),
            _ => None,
        };
        Sound {
            output: output.ok().and_then(|t| parse::level(&t)),
            input: input.ok().and_then(|t| parse::level(&t)),
            devices: devices.ok(),
            microphone_cleanup,
            playback,
            error,
        }
    }
    pub(super) async fn playback_streams(&self) -> Option<Vec<PlaybackStream>> {
        let data = self
            .controls
            .run("pactl", &["--format=json", "list", "sink-inputs"])
            .await
            .ok()?;
        parse::playback_streams(&data)
    }

    async fn microphone_cleanup(&self) -> Option<bool> {
        if !std::path::Path::new("/usr/lib/ladspa/librnnoise_ladspa.so").is_file() {
            return None;
        }
        let status = self
            .controls
            .run(
                "systemctl",
                &[
                    "--user",
                    "show",
                    MICROPHONE_CLEANUP_UNIT,
                    "-p",
                    "LoadState",
                    "-p",
                    "ActiveState",
                ],
            )
            .await
            .ok()?;
        status
            .lines()
            .any(|line| line == "LoadState=loaded")
            .then(|| status.lines().any(|line| line == "ActiveState=active"))
    }

    pub(super) async fn network(&self) -> Network {
        let run = &self.controls;
        use iced::futures::{StreamExt, stream};
        let trust = async {
            if let Some(backend) = self.enzimos().await
                && let Ok(value) = backend.query("network-trust").await
            {
                enzimos::trust_rows(&value)
            } else {
                Vec::new()
            }
        };
        let hotspot_read = async {
            if run.uses_bus() && let Some(bus) = crate::bus::system().await {
                hotspot::read(&bus).await
            } else {
                hotspot::Status::default()
            }
        };
        // Read without asking firewalld: its D-Bus reads can need an
        // administrator on locked-down systems, and a page must never prompt.
        let firewall_read = async {
            match run.tool("firewall-cmd") {
                None => None,
                Some(_) => {
                    let running = run
                        .run("systemctl", &["is-active", "firewalld.service"])
                        .await
                        .is_ok_and(|t| t.trim() == "active");
                    let config = std::fs::read_to_string("/etc/firewalld/firewalld.conf")
                        .unwrap_or_default();
                    let default_zone = config
                        .lines()
                        .find_map(|l| l.trim().strip_prefix("DefaultZone="))
                        .map(|z| z.trim().chars().take(64).collect())
                        .filter(|z: &String| !z.is_empty())
                        .unwrap_or_else(|| "public".to_owned());
                    Some(Firewall {
                        running,
                        default_zone,
                    })
                }
            }
        };
        let vpn_lock_read = async {
            if !std::path::Path::new("/usr/lib/systemd/system")
                .join(VPN_LOCK)
                .is_file()
            {
                return None;
            }
            let state = run
                .run(
                    "systemctl",
                    &["show", "-p", "ActiveState", "--value", VPN_LOCK],
                )
                .await
                .ok()?;
            Some(state.trim() == "active")
        };
        let (overview, trust, connectivity, proxy, hotspot, firewall, vpn_lock) = tokio::join!(
            self.network_overview(),
            trust,
            self.connectivity(),
            crate::network_proxy::read(run),
            hotspot_read,
            firewall_read,
            vpn_lock_read,
        );
        let Some(nm_bus::Overview {
            networking,
            wifi_radio,
            mut interfaces,
            connections: mut saved,
        }) = overview
        else {
            return Network {
                proxy,
                hotspot,
                firewall,
                vpn_lock,
                ..Network::default()
            };
        };
        let detailed: Vec<_> = interfaces
            .iter()
            .enumerate()
            .filter(|(_, i)| {
                i.state == LinkState::Connected && i.kind != InterfaceKind::Vpn
                    // A wired link waiting on 802.1X keeps its profile's sign-in.
                    || i.state == LinkState::Connecting
                        && i.kind == InterfaceKind::Ethernet
                        && !i.connection_uuid.is_empty()
            })
            .take(4)
            .map(|(index, interface)| (index, interface.clone()))
            .collect();
        let detailed = stream::iter(detailed.into_iter().map(|(index, mut interface)| async move {
            let args = [
                "-t",
                "-f",
                "GENERAL.CON-UUID,GENERAL.HWADDR,GENERAL.METERED,IP4.ADDRESS,IP4.GATEWAY,IP4.DNS,IP6.ADDRESS",
                "device",
                "show",
                &interface.device,
            ];
            let details = run.run("nmcli", &args).await.ok();
            if interface.connection_uuid.is_empty()
                && let Some(uuid) = details.as_deref().and_then(|details| {
                    details.lines()
                        .find_map(|line| line.strip_prefix("GENERAL.CON-UUID:"))
                        .filter(|uuid| !uuid.is_empty() && *uuid != "--")
                })
            {
                interface.connection_uuid = uuid.to_owned();
            }
            interface.details = details.map(|text| parse::details(&text));
            interface.profile = async {
                if interface.connection.is_empty() { return None; }
                // By UUID when known: another profile may share the name.
                let (by, key) = if interface.connection_uuid.is_empty() {
                    ("id", interface.connection.as_str())
                } else {
                    ("uuid", interface.connection_uuid.as_str())
                };
                // nmcli leaves out the fields of a section the profile lacks.
                let fields = if interface.kind == InterfaceKind::Wifi {
                    "connection.zone,connection.metered,ipv4.dns,ipv6.dns,ipv4.method,ipv4.addresses,ipv4.gateway,ipv6.method,ipv6.addresses,ipv6.gateway,802-11-wireless.ssid"
                } else {
                    "connection.zone,connection.metered,ipv4.dns,ipv6.dns,ipv4.method,ipv4.addresses,ipv4.gateway,ipv6.method,ipv6.addresses,ipv6.gateway,802-1x.eap,802-1x.identity,802-1x.anonymous-identity,802-1x.phase2-auth,802-1x.ca-cert,802-1x.system-ca-certs,802-1x.domain-suffix-match,802-1x.client-cert,802-1x.private-key"
                };
                run.run("nmcli", &["-t", "-f", fields, "connection", "show", by, key])
                    .await.ok().map(|text| parse::profile(&text))
            }.await;
            (index, interface)
        })).buffer_unordered(4).collect::<Vec<_>>().await;
        for (index, interface) in detailed {
            interfaces[index] = interface;
        }
        // Prefer the installed backend's network trust decision.
        for interface in &mut interfaces {
            if let (Some(profile), Some(row)) = (
                interface.profile.as_mut(),
                trust
                    .iter()
                    .find(|row| row.connection == interface.connection_uuid),
            ) {
                profile.trusted = row.trusted;
            }
        }
        let vpns: Vec<_> = saved
            .iter()
            .enumerate()
            .filter(|(_, c)| c.kind == ConnectionKind::Vpn && c.vpn.is_none())
            .take(16)
            .map(|(index, vpn)| (index, vpn.uuid.clone()))
            .collect();
        // Batch VPN reads because each nmcli process reloads all NetworkManager objects.
        if !vpns.is_empty() {
            let mut args = vec![
                "-t",
                "-f",
                "connection.uuid,connection.type,vpn.service-type,ipv4.never-default,connection.metered,vpn.data",
                "connection",
                "show",
            ];
            for (_, uuid) in &vpns {
                args.extend(["uuid", uuid.as_str()]);
            }
            if let Ok(text) = run.run("nmcli", &args).await {
                let details = parse::vpns(&text);
                for (index, uuid) in &vpns {
                    saved[*index].vpn = details.get(uuid).cloned();
                }
            }
        }
        let access_points = if interfaces.iter().any(|i| i.kind == InterfaceKind::Wifi) {
            let points = self.access_points(&saved, false).await.unwrap_or_default();
            // An empty list usually means no scan has run since the radio
            // came up; ask for one, at most every 30 seconds.
            static LAST_SCAN: std::sync::Mutex<Option<std::time::Instant>> =
                std::sync::Mutex::new(None);
            let due = {
                let mut last = LAST_SCAN
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let due = last.is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(30));
                if points.is_empty() && due {
                    *last = Some(std::time::Instant::now());
                }
                points.is_empty() && due
            };
            if due {
                let controls = self.controls.clone();
                // The next refresh consumes scan results; radio scans must not hold the page open.
                tokio::spawn(async move {
                    let _ = controls.run("nmcli", &["device", "wifi", "rescan"]).await;
                });
            }
            points
        } else {
            Vec::new()
        };
        Network {
            proxy,
            hotspot,
            networking: Some(networking),
            vpn_lock,
            firewall,
            wifi_radio,
            interfaces,
            access_points,
            wifi: saved
                .iter()
                .filter(|c| c.kind == ConnectionKind::Wifi)
                .cloned()
                .collect(),
            vpns: saved
                .into_iter()
                .filter(|c| c.kind == ConnectionKind::Vpn)
                .collect(),
            connectivity,
        }
    }
    async fn network_overview(&self) -> Option<nm_bus::Overview> {
        let run = &self.controls;
        if run.uses_bus()
            && let Some(bus) = crate::bus::system().await
            && let Some(overview) = nm_bus::overview(&bus).await
        {
            return Some(overview);
        }
        let (state, devices, radio, connections) = tokio::join!(
            run.run("nmcli", &["-t", "-f", "NETWORKING", "general"]),
            run.run(
                "nmcli",
                &[
                    "-t",
                    "-f",
                    "DEVICE,TYPE,STATE,CONNECTION",
                    "device",
                    "status"
                ]
            ),
            run.run("nmcli", &["-t", "-f", "WIFI", "radio"]),
            run.run(
                "nmcli",
                &["-t", "-f", "NAME,UUID,TYPE,ACTIVE", "connection", "show"]
            ),
        );
        Some(nm_bus::Overview {
            networking: state.ok()?.trim() == "enabled",
            wifi_radio: radio.ok().and_then(|v| match v.trim() {
                "enabled" => Some(true),
                "disabled" => Some(false),
                _ => None,
            }),
            interfaces: parse::interfaces(devices.as_deref().unwrap_or_default()),
            connections: parse::connections(connections.as_deref().unwrap_or_default()),
        })
    }

    async fn access_points(
        &self,
        saved: &[SavedConnection],
        rescan: bool,
    ) -> Result<Vec<AccessPoint>, String> {
        let names = saved
            .iter()
            .filter(|c| c.kind == ConnectionKind::Wifi)
            .map(|c| c.ssid.clone().unwrap_or_else(|| c.name.clone()))
            .collect::<Vec<_>>();
        let args = [
            "-t",
            "-f",
            "IN-USE,SSID,SIGNAL,SECURITY",
            "device",
            "wifi",
            "list",
            "--rescan",
            if rescan { "yes" } else { "no" },
        ];
        let output = if rescan {
            self.controls
                .run_with("nmcli", &args, None, std::time::Duration::from_secs(12))
                .await
                .map_err(|_| tr("shell-network-settings-are-unavailable").to_owned())?
        } else {
            self.controls.run("nmcli", &args).await?
        };
        Ok(parse::access_points(&output, &names))
    }

    /// Read the links and access points used by the Control Center.
    pub async fn control_network(&self, rescan: bool) -> Result<Network, String> {
        let Some(nm_bus::Overview {
            networking,
            wifi_radio,
            interfaces,
            connections,
        }) = self.network_overview().await
        else {
            return Ok(Network::default());
        };
        let access_points = if wifi_radio == Some(true)
            && interfaces
                .iter()
                .any(|item| item.kind == InterfaceKind::Wifi)
        {
            self.access_points(&connections, rescan && self.writes_allowed)
                .await?
        } else {
            Vec::new()
        };
        Ok(Network {
            networking: Some(networking),
            wifi_radio,
            interfaces,
            access_points,
            ..Network::default()
        })
    }

    // Connectivity reads do not trigger NetworkManager probes.
    pub(super) async fn connectivity(&self) -> crate::network_connectivity::Connectivity {
        use crate::network_connectivity::{Connectivity, State, busctl_value, valid_uri};
        let run = &self.controls;
        if run.uses_bus()
            && let Some(system) = crate::bus::system().await
            && let Some(connectivity) = crate::network_connectivity::current(&system).await
        {
            return Connectivity {
                devices: None,
                ..connectivity
            };
        }
        let property = |name: &'static str| async move {
            let args = [
                "--system",
                "get-property",
                "org.freedesktop.NetworkManager",
                "/org/freedesktop/NetworkManager",
                "org.freedesktop.NetworkManager",
                name,
            ];
            run.run("busctl", &args)
                .await
                .ok()
                .and_then(|text| busctl_value(&text))
        };
        let (state, available, enabled, uri) = tokio::join!(
            run.run("nmcli", &["-t", "-f", "CONNECTIVITY", "general"]),
            property("ConnectivityCheckAvailable"),
            property("ConnectivityCheckEnabled"),
            property("ConnectivityCheckUri"),
        );
        Connectivity {
            state: state
                .map(|text| State::from_word(&text))
                .unwrap_or_default(),
            checks: (available.as_deref() == Some("true"))
                .then(|| enabled.as_deref() == Some("true")),
            uri: uri.filter(|uri| valid_uri(uri)),
            devices: None,
        }
    }
    pub(super) async fn bluetooth(&self) -> Bluetooth {
        const NEARBY_LIMIT: usize = 12;

        let present = std::fs::read_dir(self.controls.sysfs().join("class/bluetooth"))
            .is_ok_and(|mut e| e.next().is_some());
        if !present {
            return Bluetooth::default();
        }
        let mut bluetooth = self.bluetooth_devices(NEARBY_LIMIT).await;
        self.bluetooth_extras(&mut bluetooth).await;
        bluetooth
    }
    /// Battery levels UPower has for devices BlueZ gives none for (classic
    /// HID keyboards and mice report through the kernel), and the audio
    /// profiles of connected headsets and speakers.
    async fn bluetooth_extras(&self, bluetooth: &mut Bluetooth) {
        let run = &self.controls;
        if !bluetooth.devices.iter().any(|d| d.connected) {
            return;
        }
        let needs_battery = bluetooth.devices.iter().any(|d| d.connected && d.battery.is_none());
        let audio = bluetooth.devices.iter().any(|d| {
            d.connected
                && matches!(d.kind, DeviceKind::Headphones | DeviceKind::Speaker | DeviceKind::Other)
        });
        let (batteries, dump) = tokio::join!(
            async {
                match (needs_battery && run.uses_bus()).then(crate::bus::system) {
                    Some(system) => match system.await {
                        Some(system) => upower_bluetooth_batteries(&system).await,
                        None => Default::default(),
                    },
                    None => Default::default(),
                }
            },
            async {
                if audio && run.tool("wpctl").is_some() {
                    run.run("pw-dump", &[]).await.ok()
                } else {
                    None
                }
            },
        );
        let profiles = dump
            .as_deref()
            .map(crate::bluetooth_audio::parse_dump)
            .unwrap_or_default();
        for device in bluetooth.devices.iter_mut().filter(|d| d.connected) {
            if device.battery.is_none() {
                device.battery = batteries.get(&device.address.to_ascii_uppercase()).copied();
            }
            device.audio = profiles
                .iter()
                .find(|p| p.address.eq_ignore_ascii_case(&device.address))
                .map(|p| p.profiles.clone());
        }
    }
    async fn bluetooth_devices(&self, nearby_limit: usize) -> Bluetooth {
        use iced::futures::{StreamExt, stream};
        let run = &self.controls;
        if run.uses_bus()
            && let Some(system) = crate::bus::system().await
            && let Some(bluetooth) = bluez_bus(&system, nearby_limit).await
        {
            return bluetooth;
        }
        let Some(adapter) = run
            .run("bluetoothctl", &["--timeout", "1", "show"])
            .await
            .ok()
            .and_then(|t| parse::adapter(&t))
        else {
            return Bluetooth {
                service_unavailable: true,
                ..Bluetooth::default()
            };
        };
        let (paired, connected, all) = tokio::join!(
            run.run("bluetoothctl", &["devices", "Paired"]),
            run.run("bluetoothctl", &["devices", "Connected"]),
            run.run("bluetoothctl", &["devices"]),
        );
        let connected: std::collections::HashSet<String> =
            parse::device_lines(connected.as_deref().unwrap_or_default())
                .into_iter()
                .map(|(address, _)| address)
                .collect();
        let paired_list = parse::device_lines(paired.as_deref().unwrap_or_default());
        let paired_addresses: std::collections::HashSet<String> = paired_list
            .iter()
            .map(|(address, _)| address.clone())
            .collect();
        let mut devices: Vec<BluetoothDevice> = stream::iter(paired_list.into_iter().map(
            |(address, name)| {
                let is_connected = connected.contains(&address);
                async move {
                    let info = run.run("bluetoothctl", &["info", &address]).await;
                    let kind = info
                        .as_deref()
                        .map_or(DeviceKind::Other, parse::device_icon);
                    BluetoothDevice {
                        connected: is_connected,
                        address,
                        name,
                        kind,
                        paired: true,
                        battery: info.as_deref().ok().and_then(parse::device_battery),
                        audio: None,
                    }
                }
            },
        ))
        .buffer_unordered(8)
        .collect()
        .await;
        devices.sort_by_cached_key(|d| {
            (!d.connected, parse::natural_key(&d.name), d.address.clone())
        });
        let mut nearby: Vec<BluetoothDevice> =
            parse::device_lines(all.as_deref().unwrap_or_default())
                .into_iter()
                .filter(|(address, name)| {
                    !paired_addresses.contains(address)
                        && !name.is_empty()
                        && name.replace('-', ":") != *address
                })
                .map(|(address, name)| BluetoothDevice {
                    address,
                    name,
                    kind: DeviceKind::Other,
                    paired: false,
                    connected: false,
                    battery: None,
                    audio: None,
                })
                .collect();
        nearby.sort_by_cached_key(|d| (parse::natural_key(&d.name), d.address.clone()));
        nearby.truncate(nearby_limit);
        Bluetooth {
            adapter: Some(adapter),
            service_unavailable: false,
            devices,
            nearby,
        }
    }
    pub(crate) async fn power_profiles(&self) -> Option<Profiles> {
        let run = &self.controls;
        let mut profiles = None;
        for (service, path, interface) in PROFILE_SERVICES {
            let active = run
                .run(
                    "busctl",
                    &[
                        "--system",
                        "get-property",
                        service,
                        path,
                        interface,
                        "ActiveProfile",
                    ],
                )
                .await;
            if let Some(active) = active.ok().and_then(|t| parse::busctl_string(&t)) {
                let list = run
                    .run(
                        "busctl",
                        &[
                            "--system",
                            "--json=short",
                            "get-property",
                            service,
                            path,
                            interface,
                            "Profiles",
                        ],
                    )
                    .await;
                let mut available = parse::busctl_profiles(list.as_deref().unwrap_or_default());
                if available.is_empty() {
                    available = vec!["power-saver".into(), "balanced".into()];
                }
                profiles = Some(Profiles { active, available });
                break;
            }
        }
        profiles
    }

    pub(super) async fn power(&self) -> Power {
        let run = &self.controls;
        let battery = match crate::battery_warnings::reading().await {
            Some((b, _)) => Some(BatteryState {
                percent: b.percent,
                charging: b.charging,
                state: if b.charging {
                    tr("shell-charging")
                } else if b.external_power && b.percent >= 95 {
                    tr("shell-fully-charged")
                } else if b.external_power {
                    tr("shell-plugged-in-not-charging")
                } else {
                    tr("shell-on-battery")
                }
                .into(),
                remaining: crate::battery_estimate::describe(b.estimate),
            }),
            None => match run
                .run(
                    "upower",
                    &["-i", "/org/freedesktop/UPower/devices/DisplayDevice"],
                )
                .await
            {
                Ok(text) => parse::upower_battery(&text),
                Err(_) => run.battery().await.map(|b| BatteryState {
                    percent: b.percent,
                    charging: b.charging,
                    state: if b.charging {
                        tr("shell-charging")
                    } else {
                        tr("shell-on-battery")
                    }
                    .into(),
                    remaining: None,
                }),
            },
        };
        let profiles = self.power_profiles().await;
        let lid = run
            .run(
                "busctl",
                &[
                    "--system",
                    "get-property",
                    "org.freedesktop.UPower",
                    "/org/freedesktop/UPower",
                    "org.freedesktop.UPower",
                    "LidIsPresent",
                ],
            )
            .await
            .is_ok_and(|t| t.trim() == "b true");
        let critical = match self.enzimos().await {
            None => Backed::Missing,
            Some(backend) => match backend.query("power-policy").await {
                Ok(value) => enzimos::critical_battery(&value).map_or_else(
                    || Backed::Refused(enzimos::Refusal::Invalid.message()),
                    Backed::Ready,
                ),
                // Older backends omit this preference.
                Err(enzimos::Refusal::Code(code)) if code == "operation-unavailable" => {
                    Backed::Missing
                }
                Err(refusal) => Backed::Refused(refusal.message()),
            },
        };
        let memory = match self.enzimos().await {
            None => Backed::Missing,
            Some(backend) => match backend.query("memory-policy").await {
                Ok(value) => enzimos::memory_policy(&value).map_or_else(
                    || Backed::Refused(enzimos::Refusal::Invalid.message()),
                    Backed::Ready,
                ),
                Err(enzimos::Refusal::Code(code)) if code == "operation-unavailable" => {
                    Backed::Missing
                }
                Err(refusal) => Backed::Refused(refusal.message()),
            },
        };
        let tmp_storage = match self.enzimos().await {
            None => Backed::Missing,
            Some(backend) => match backend.query("tmp-storage").await {
                Ok(value) => enzimos::tmp_storage(&value).map_or_else(
                    || Backed::Refused(enzimos::Refusal::Invalid.message()),
                    Backed::Ready,
                ),
                Err(enzimos::Refusal::Code(code)) if code == "operation-unavailable" => {
                    Backed::Missing
                }
                Err(refusal) => Backed::Refused(refusal.message()),
            },
        };
        let (game_mode, game_preferences, thermal) = tokio::join!(
            crate::game_mode::read(),
            tokio::task::spawn_blocking(crate::game_mode::preferences::read),
            crate::thermal::read(),
        );
        Power {
            thermal,
            battery,
            lid,
            profiles,
            critical,
            memory,
            tmp_storage,
            game_mode,
            game_preferences: game_preferences.unwrap_or_default(),
        }
    }
    pub(super) async fn discover_printers(&self) -> Vec<Discovered> {
        // Both plain and TLS IPP; ipp-usb publishes USB printers on localhost.
        let find = |service: &'static str| async move {
            let args = [
                "-T",
                "4",
                service,
                "--exec",
                "echo",
                "{service_name}\t{}",
                ";",
            ];
            self.controls
                .run_with("ippfind", &args, None, std::time::Duration::from_secs(8))
                .await
                .unwrap_or_default()
        };
        // Older USB and network printers come from CUPS's own backends.
        let legacy = async {
            self.controls
                .run_with(
                    "lpinfo",
                    &["-l", "--timeout", "8", "-v"],
                    None,
                    std::time::Duration::from_secs(20),
                )
                .await
                .unwrap_or_default()
        };
        let ((secure, plain), legacy) = tokio::join!(
            async { tokio::join!(find("_ipps._tcp"), find("_ipp._tcp")) },
            legacy
        );
        let added = self.printers().await.printers;
        let mut found: Vec<Discovered> = parse::discovered(&format!("{secure}\n{plain}"));
        for (name, uri, id) in parse::legacy_devices(&legacy) {
            // A USB printer that also prints driverless over IPP (ipp-usb)
            // is already listed under its own name.
            if found.iter().any(|d| d.name == name) {
                continue;
            }
            let mut drivers = String::new();
            if !id.is_empty() {
                drivers = self
                    .controls
                    .run_with(
                        "lpinfo",
                        &["--device-id", &id, "-m"],
                        None,
                        std::time::Duration::from_secs(15),
                    )
                    .await
                    .unwrap_or_default();
            }
            if drivers.trim().is_empty() {
                drivers = self
                    .controls
                    .run_with(
                        "lpinfo",
                        &["--make-and-model", &name, "-m"],
                        None,
                        std::time::Duration::from_secs(15),
                    )
                    .await
                    .unwrap_or_default();
            }
            let driver = parse::best_driver(&drivers);
            found.push(Discovered {
                name,
                uri,
                unsupported: driver.is_none(),
                driver,
            });
        }
        found
            .into_iter()
            .filter(|d| !added.iter().any(|p| p.name == printer_queue_name(&d.name)))
            .collect()
    }
    pub(super) async fn printers(&self) -> Printers {
        let run = &self.controls;
        if run.tool("lpstat").is_none() {
            return Printers::default();
        }
        let running = run
            .run("lpstat", &["-r"])
            .await
            .is_ok_and(|t| t.contains("scheduler is running"));
        if !running {
            return Printers {
                scheduler: Some(false),
                ..Printers::default()
            };
        }
        let user = std::env::var("USER")
            .or_else(|_| std::env::var("LOGNAME"))
            .unwrap_or_default();
        // Use only the user filter because lpstat lists jobs once per listing option.
        let job_args = ["-W", "not-completed", "-l", "-u", user.as_str()];
        let (status, default, jobs, admin) = tokio::join!(
            run.run("lpstat", &["-l", "-p"]),
            run.run("lpstat", &["-d"]),
            run.run("lpstat", &job_args),
            crate::cups_admin::available(),
        );
        Printers {
            scheduler: Some(true),
            printers: parse::printers(
                status.as_deref().unwrap_or_default(),
                default.as_deref().unwrap_or_default(),
            ),
            jobs: if user.is_empty() {
                Vec::new()
            } else {
                crate::cups_admin::jobs(jobs.as_deref().unwrap_or_default(), &user)
            },
            admin,
        }
    }
    pub(super) async fn clock(&self) -> Clock {
        static ZONES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
        let zones = match ZONES.get() {
            Some(zones) => zones.clone(),
            None => {
                let listed = self.controls.run("timedatectl", &["list-timezones"]).await;
                let zones: Vec<String> = listed
                    .as_deref()
                    .unwrap_or_default()
                    .lines()
                    .filter(|z| parse::valid_zone(z))
                    .map(str::to_owned)
                    .collect();
                if !zones.is_empty() {
                    let _ = ZONES.set(zones.clone());
                }
                zones
            }
        };
        let mut clock = self.clock_state().await;
        clock.zones = zones;
        clock
    }
    async fn clock_state(&self) -> Clock {
        match self.controls.run("timedatectl", &["show"]).await {
            Ok(text) => parse::clock(&text),
            Err(_) => Clock {
                timezone: std::fs::read_link("/etc/localtime").ok().and_then(|p| {
                    let text = p.to_string_lossy().into_owned();
                    text.split_once("zoneinfo/")
                        .map(|(_, zone)| zone.to_owned())
                }),
                ..Clock::default()
            },
        }
    }
    /// Measure the configured personal folders on demand without following links.
    pub async fn home_storage(&self) -> Result<Vec<(String, u64)>, String> {
        let failure = || tr("shell-home-storage-unavailable").to_owned();
        if self.demo {
            return Ok(vec![(tr("shell-documents").into(), 12_300_000)]);
        }
        let folders = tokio::task::spawn_blocking(|| {
            let home = crate::chooser_places::home().canonicalize().ok()?;
            home.parent()?;
            let mut folders = crate::chooser_places::user_folders()
                .into_iter()
                .filter_map(|place| Some((place.label, place.path.canonicalize().ok()?)))
                .filter(|(_, path)| path != &home && path.starts_with(&home))
                .collect::<Vec<_>>();
            // A configured folder nested in another is already included.
            folders.sort_by(|(_, a), (_, b)| a.cmp(b));
            let mut distinct: Vec<(String, std::path::PathBuf)> = Vec::new();
            for (label, path) in folders {
                if !distinct.iter().any(|(_, parent)| path.starts_with(parent)) {
                    distinct.push((label, path));
                }
            }
            Some(distinct)
        })
        .await
        .ok()
        .flatten()
        .ok_or_else(failure)?;
        let mut sizes = Vec::new();
        for (label, path) in folders {
            let Some(path) = path.to_str() else { continue };
            let output = self
                .controls
                .run_with(
                    "du",
                    &[
                        "--summarize",
                        "--one-file-system",
                        "--block-size=1",
                        "--",
                        path,
                    ],
                    None,
                    std::time::Duration::from_secs(2),
                )
                .await;
            if let Ok(output) = output
                && let Some(size) = output
                    .split_ascii_whitespace()
                    .next()
                    .and_then(|size| size.parse::<u64>().ok())
            {
                sizes.push((label, size));
            }
        }
        if sizes.is_empty() {
            Err(failure())
        } else {
            Ok(sizes)
        }
    }

    pub(super) async fn about(&self) -> About {
        let read = |path: &str| std::fs::read_to_string(path).ok();
        let gpus = self
            .controls
            .run("lspci", &["-mm", "-d", "::0300"])
            .await
            .map(|t| parse::gpus(&t))
            .unwrap_or_default();
        let gpus = if gpus.is_empty() {
            let three_d = self.controls.run("lspci", &["-mm", "-d", "::0302"]).await;
            three_d.map(|t| parse::gpus(&t)).unwrap_or_default()
        } else {
            gpus
        };
        let disk = rustix::fs::statvfs("/").ok().map(|s| {
            let block = s.f_frsize.max(1);
            (s.f_blocks * block, s.f_bavail * block)
        });
        let compositor = if std::env::var_os("ENZUI_HYPR_RUNROOT").is_some()
            || std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
        {
            Some("Hyprland".to_owned())
        } else if std::env::var_os("SWAYSOCK").is_some()
            || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|_| {
                std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.eq_ignore_ascii_case("sway"))
            })
        {
            Some("Sway".to_owned())
        } else {
            std::env::var("XDG_CURRENT_DESKTOP")
                .ok()
                .filter(|d| !d.is_empty() && d.len() <= 32 && !d.eq_ignore_ascii_case("enzui"))
        };
        let enzimos = match self.enzimos().await {
            Some(backend) => backend
                .query("system")
                .await
                .ok()
                .map(|v| enzimos::SystemState::from_json(&v)),
            None => None,
        };
        let os_release = read("/etc/os-release").or_else(|| read("/usr/lib/os-release"));
        About {
            enzimos,
            crashes: crate::crash_reports::read().await.map(std::sync::Arc::new),
            compositor,
            hostname: read("/proc/sys/kernel/hostname")
                .map(|t| t.trim().chars().take(64).collect()),
            os: os_release.as_deref().and_then(parse::os_release),
            os_build: os_release.as_deref().and_then(parse::os_build),
            kernel: read("/proc/sys/kernel/osrelease").map(|t| t.trim().to_owned()),
            cpu: read("/proc/cpuinfo").and_then(|t| parse::cpu_model(&t)),
            threads: std::thread::available_parallelism().ok().map(usize::from),
            memory_kib: read("/proc/meminfo").and_then(|t| parse::memory_kib(&t)),
            gpus,
            disk,
        }
    }
    pub(super) async fn updates(&self) -> Backed<enzimos::SystemState> {
        let Some(backend) = self.enzimos().await else {
            return Backed::Missing;
        };
        let (system, recovery_job) = tokio::join!(backend.query("system"), super::recovery_status());
        match system {
            Ok(value) => {
                let mut state = enzimos::SystemState::from_json(&value);
                state.recovery_job = recovery_job;
                state.last_update_check =
                    std::fs::metadata("/var/lib/enzimos-update-status/last-checked")
                        .and_then(|metadata| metadata.modified())
                        .ok()
                        .map(chrono::DateTime::from);
                Backed::Ready(state)
            }
            Err(refusal) => Backed::Refused(updates_refusal_message(&refusal, recovery_job)),
        }
    }
    pub(super) async fn safety(&self) -> Backed<enzimos::Safety> {
        let Some(backend) = self.enzimos().await else {
            return Backed::Missing;
        };
        let (history, backups, queries, operations, capabilities) = tokio::join!(
            backend.query("history"),
            backend.query("backups"),
            backend.queries(),
            backend.operations(),
            backend.capabilities()
        );
        let mut safety = match (history, backups) {
            (Ok(history), Ok(backups)) => enzimos::Safety::from_json(&history, &backups),
            (Err(refusal), _) | (_, Err(refusal)) => return Backed::Refused(refusal.message()),
        };
        safety.operations = operations;
        let capabilities = capabilities.ok();
        safety.setup_available = capabilities
            .as_ref()
            .is_some_and(super::backup_setup::available);
        if safety.setup_available
            && !safety.local_configured
            && let Ok(value) = backend.query("backup-candidates").await
        {
            safety.candidates = super::backup_setup::candidates(&value).ok();
        }
        safety.recovery_available = capabilities.as_ref().is_some_and(|caps| {
            caps.pointer("/backup_recovery/schema")
                .and_then(serde_json::Value::as_u64)
                == Some(1)
                && caps
                    .pointer("/backup_recovery/export")
                    .and_then(serde_json::Value::as_str)
                    == Some("BackupRecoveryExport(s)->sh")
                && caps
                    .pointer("/backup_recovery/confirm")
                    .and_then(serde_json::Value::as_str)
                    == Some("BackupRecoveryConfirm(s)->s")
        });
        // Lists only from releases that offer them; a failed list leaves that part out.
        let offered = |name: &str| queries.iter().any(|query| query == name);
        if offered("snapshots")
            && let Ok(value) = backend.query("snapshots").await
        {
            safety.lists = Some(super::backups::snapshots(&value));
        }
        if offered("backup-points") {
            match backend.query("backup-points").await {
                Ok(value) => safety.points = Some(super::backups::points(&value)),
                Err(refusal) => safety.points_error = Some(refusal.message()),
            }
        }
        Backed::Ready(safety)
    }
}

async fn bluez_bus(system: &zbus::Connection, nearby_limit: usize) -> Option<Bluetooth> {
    use zbus::zvariant::{OwnedObjectPath, OwnedValue};

    let objects = zbus::fdo::ObjectManagerProxy::builder(system)
        .destination("org.bluez")
        .ok()?
        .path("/")
        .ok()?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
        .ok()?;
    let managed = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        objects.get_managed_objects(),
    )
    .await
    .ok()?
    .ok()?;
    fn find_iface<'a>(
        interfaces: &'a std::collections::HashMap<
            zbus::names::OwnedInterfaceName,
            std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
        >,
        target: &str,
    ) -> Option<&'a std::collections::HashMap<String, zbus::zvariant::OwnedValue>> {
        interfaces
            .iter()
            .find(|(name, _)| name.as_str() == target)
            .map(|(_, props)| props)
    }
    let string_prop = |props: &std::collections::HashMap<String, OwnedValue>, key: &str| {
        props
            .get(key)
            .and_then(|value| String::try_from(value.clone()).ok())
    };
    let bool_prop = |props: &std::collections::HashMap<String, OwnedValue>, key: &str| {
        props.get(key).and_then(|value| bool::try_from(value).ok())
    };
    let mut adapters: Vec<_> = managed
        .iter()
        .filter_map(|(path, interfaces)| {
            Some((path.as_str(), find_iface(interfaces, "org.bluez.Adapter1")?))
        })
        .collect();
    adapters.sort_by_key(|(path, _)| *path);
    let (adapter_path, adapter_props) = adapters.into_iter().next()?;
    let name = string_prop(adapter_props, "Alias")
        .filter(|value| !value.is_empty())
        .or_else(|| string_prop(adapter_props, "Name"))
        .unwrap_or_default()
        .chars()
        .take(64)
        .collect();
    let adapter = Adapter {
        name,
        powered: bool_prop(adapter_props, "Powered").unwrap_or(false),
        discoverable: bool_prop(adapter_props, "Discoverable").unwrap_or(false),
    };
    let mut devices = Vec::new();
    let mut nearby = Vec::new();
    let mut paired_addresses = std::collections::HashSet::new();
    let mut entries: Vec<_> = managed.iter().collect();
    entries.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    for (_, interfaces) in entries {
        let Some(props) = find_iface(interfaces, "org.bluez.Device1") else {
            continue;
        };
        if let Some(device_adapter) = props
            .get("Adapter")
            .and_then(|value| OwnedObjectPath::try_from(value.clone()).ok())
            && device_adapter.as_str() != adapter_path
        {
            continue;
        }
        let Some(address) =
            string_prop(props, "Address").filter(|address| parse::valid_bluetooth_address(address))
        else {
            continue;
        };
        let name: String = string_prop(props, "Alias")
            .filter(|value| !value.is_empty())
            .or_else(|| string_prop(props, "Name"))
            .unwrap_or_default()
            .trim()
            .chars()
            .take(64)
            .collect();
        let paired = bool_prop(props, "Paired").unwrap_or(false);
        let connected = bool_prop(props, "Connected").unwrap_or(false);
        let kind = string_prop(props, "Icon")
            .map_or(DeviceKind::Other, |icon| parse::device_icon_name(&icon));
        let battery = find_iface(interfaces, "org.bluez.Battery1")
            .and_then(|battery| battery.get("Percentage"))
            .and_then(|value| u8::try_from(value).ok())
            .filter(|percent| *percent <= 100);
        if paired {
            if paired_addresses.insert(address.clone()) {
                devices.push(BluetoothDevice {
                    address,
                    name,
                    kind,
                    paired: true,
                    connected,
                    battery,
                    audio: None,
                });
            }
        } else if !name.is_empty() && name.replace('-', ":") != address {
            nearby.push(BluetoothDevice {
                address,
                name,
                kind,
                paired: false,
                connected: false,
                battery: None,
                audio: None,
            });
        }
    }
    devices.sort_by_cached_key(|d| (!d.connected, parse::natural_key(&d.name), d.address.clone()));
    nearby.retain(|d| !paired_addresses.contains(&d.address));
    nearby.sort_by_cached_key(|d| (parse::natural_key(&d.name), d.address.clone()));
    nearby.truncate(nearby_limit);
    Some(Bluetooth {
        adapter: Some(adapter),
        service_unavailable: false,
        devices,
        nearby,
    })
}

/// UPower's Bluetooth batteries by upper-case device address.
async fn upower_bluetooth_batteries(
    system: &zbus::Connection,
) -> std::collections::HashMap<String, u8> {
    use zbus::zvariant::OwnedObjectPath;
    const SERVICE: &str = "org.freedesktop.UPower";
    let read = async {
        let upower = zbus::Proxy::new(system, SERVICE, "/org/freedesktop/UPower", SERVICE)
            .await
            .ok()?;
        let paths: Vec<OwnedObjectPath> = upower.call("EnumerateDevices", &()).await.ok()?;
        let mut batteries = std::collections::HashMap::new();
        for path in paths.into_iter().take(64) {
            let Ok(device) = zbus::proxy::Builder::<zbus::Proxy<'_>>::new(system)
                .destination(SERVICE)
                .and_then(|b| b.path(path))
                .and_then(|b| b.interface("org.freedesktop.UPower.Device"))
                .map(|b| b.cache_properties(zbus::proxy::CacheProperties::No))
            else {
                continue;
            };
            let Ok(device) = device.build().await else {
                continue;
            };
            // The laptop's own battery and mains are power supplies.
            if device.get_property::<bool>("PowerSupply").await.unwrap_or(true) {
                continue;
            }
            let (serial, native) = (
                device.get_property::<String>("Serial").await.unwrap_or_default(),
                device.get_property::<String>("NativePath").await.unwrap_or_default(),
            );
            let Some(address) = parse::upower_bluetooth_address(&serial, &native) else {
                continue;
            };
            if let Ok(percent) = device.get_property::<f64>("Percentage").await
                && (0.0..=100.0).contains(&percent)
            {
                batteries.insert(address, percent.round() as u8);
            }
        }
        Some(batteries)
    };
    tokio::time::timeout(std::time::Duration::from_secs(1), read)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

fn updates_refusal_message(
    refusal: &enzimos::Refusal,
    recovery_job: Option<enzimos::RecoveryJob>,
) -> String {
    match recovery_job {
        Some(job) if job.is_active() => super::recovery_wait_message(job),
        _ => refusal.message(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_recovery_publication_does_not_mask_update_refusal() {
        let refusal = enzimos::Refusal::Code("service-busy".into());
        assert_eq!(
            updates_refusal_message(&refusal, Some(enzimos::RecoveryJob::PublicationFailed)),
            refusal.message()
        );
        assert_eq!(
            updates_refusal_message(&refusal, Some(enzimos::RecoveryJob::BuildImage)),
            super::super::recovery_wait_message(enzimos::RecoveryJob::BuildImage)
        );
        assert_eq!(
            updates_refusal_message(&refusal, Some(enzimos::RecoveryJob::PublishEnvironment)),
            super::super::recovery_wait_message(enzimos::RecoveryJob::PublishEnvironment)
        );
        assert_eq!(updates_refusal_message(&refusal, None), refusal.message());
    }

    #[tokio::test]
    async fn bluetooth_classifies_all_paired_devices_and_caps_only_nearby() {
        use std::fmt::Write as _;
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("class/bluetooth/hci0")).unwrap();
        let mut paired = String::new();
        let mut all = String::new();
        for i in 1..=20 {
            let line = format!("Device AA:BB:CC:DD:EE:{i:02X} Device {i:02}\n");
            paired.push_str(&line);
            all.push_str(&line);
        }
        for i in 21..=40 {
            writeln!(all, "Device AA:BB:CC:DD:EE:{i:02X} Device {i:02}").unwrap();
        }
        std::fs::write(root.path().join("paired"), &paired).unwrap();
        std::fs::write(root.path().join("all"), &all).unwrap();
        let script = root.path().join("bluetoothctl");
        std::fs::write(
            &script,
            format!(
                r#"#!/bin/sh
case "$*" in
  *"show") printf 'Alias: Test Adapter\nPowered: yes\nDiscoverable: no\n';;
  "devices Paired") cat '{}';;
  "devices Connected") printf 'Device AA:BB:CC:DD:EE:14 Device 20\n';;
  "devices") cat '{}';;
  info\ *) printf 'Icon: audio-headphones\n';;
  *) exit 1;;
esac
"#,
                root.path().join("paired").display(),
                root.path().join("all").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

        let settings = SystemSettings {
            controls: crate::system_controls::SystemControls::fixture(root.path()),
            demo: false,
            writes_allowed: true,
            enzimos: std::sync::Arc::new(tokio::sync::OnceCell::new_with(Some(None))),
        };
        let bt = settings.bluetooth().await;
        assert!(bt.adapter.as_ref().is_some_and(|a| a.powered));
        assert_eq!(bt.devices.len(), 20);
        assert_eq!(bt.devices[0].address, "AA:BB:CC:DD:EE:14");
        assert!(bt.devices[0].connected && bt.devices[0].paired);
        assert_eq!(bt.nearby.len(), 12);
        assert!(
            bt.nearby
                .iter()
                .all(|d| !d.paired && !bt.devices.iter().any(|p| p.address == d.address))
        );
    }

    mod battery_fixtures {
        use std::collections::HashMap;
        use zbus::zvariant::{OwnedObjectPath, OwnedValue, Str};

        type Properties = HashMap<String, OwnedValue>;
        pub(super) struct Bluez;
        #[zbus::interface(name = "org.freedesktop.DBus.ObjectManager")]
        impl Bluez {
            fn get_managed_objects(&self) -> HashMap<OwnedObjectPath, HashMap<String, Properties>> {
                let text = |v: &str| OwnedValue::from(Str::from(v.to_owned()));
                let path = |p: &str| OwnedObjectPath::try_from(p).unwrap();
                let adapter = || {
                    let path = zbus::zvariant::ObjectPath::try_from("/org/bluez/hci0").unwrap();
                    OwnedValue::try_from(zbus::zvariant::Value::from(path)).unwrap()
                };
                let device = |address: &str, name: &str, icon: &str| {
                    Properties::from([
                        ("Address".into(), text(address)),
                        ("Alias".into(), text(name)),
                        ("Icon".into(), text(icon)),
                        ("Paired".into(), OwnedValue::from(true)),
                        ("Connected".into(), OwnedValue::from(true)),
                        ("Adapter".into(), adapter()),
                    ])
                };
                HashMap::from([
                    (
                        path("/org/bluez/hci0"),
                        HashMap::from([(
                            "org.bluez.Adapter1".into(),
                            Properties::from([
                                ("Alias".into(), text("Laptop")),
                                ("Powered".into(), OwnedValue::from(true)),
                            ]),
                        )]),
                    ),
                    (
                        path("/org/bluez/hci0/dev_AC_80_0A_11_22_33"),
                        HashMap::from([
                            ("org.bluez.Device1".into(), device("AC:80:0A:11:22:33", "Earbuds", "audio-headset")),
                            (
                                "org.bluez.Battery1".into(),
                                Properties::from([("Percentage".into(), OwnedValue::from(80u8))]),
                            ),
                        ]),
                    ),
                    (
                        path("/org/bluez/hci0/dev_E4_17_D8_44_55_66"),
                        HashMap::from([(
                            "org.bluez.Device1".into(),
                            device("E4:17:D8:44:55:66", "Keyboard", "input-keyboard"),
                        )]),
                    ),
                ])
            }
        }

        pub(super) struct UPower;
        #[zbus::interface(name = "org.freedesktop.UPower")]
        impl UPower {
            fn enumerate_devices(&self) -> Vec<OwnedObjectPath> {
                ["battery_BAT0", "keyboard_hid_e4o17od8o44o55o66_battery"]
                    .map(|n| OwnedObjectPath::try_from(format!("/org/freedesktop/UPower/devices/{n}")).unwrap())
                    .into()
            }
        }

        pub(super) struct Power {
            pub supply: bool,
            pub serial: &'static str,
            pub native: &'static str,
            pub percent: f64,
        }
        #[zbus::interface(name = "org.freedesktop.UPower.Device")]
        impl Power {
            #[zbus(property)]
            fn power_supply(&self) -> bool {
                self.supply
            }
            #[zbus(property)]
            fn serial(&self) -> &str {
                self.serial
            }
            #[zbus(property)]
            fn native_path(&self) -> &str {
                self.native
            }
            #[zbus(property)]
            fn percentage(&self) -> f64 {
                self.percent
            }
        }
    }

    #[tokio::test]
    async fn bluetooth_batteries_come_from_bluez_and_upower_for_any_device() {
        use battery_fixtures::{Bluez, Power, UPower};
        let bus = crate::test_bus::Bus::start();
        let _bluez = bus.serve("org.bluez", "/", Bluez).await;
        let upower = bus.serve("org.freedesktop.UPower", "/org/freedesktop/UPower", UPower).await;
        for (name, power) in [
            ("battery_BAT0", Power { supply: true, serial: "", native: "BAT0", percent: 55.0 }),
            (
                "keyboard_hid_e4o17od8o44o55o66_battery",
                Power {
                    supply: false,
                    serial: "e4:17:d8:44:55:66",
                    native: "hid-e4:17:d8:44:55:66-battery",
                    percent: 44.6,
                },
            ),
        ] {
            upower
                .object_server()
                .at(format!("/org/freedesktop/UPower/devices/{name}"), power)
                .await
                .unwrap();
        }
        let client = bus.client().await;
        let bluetooth = bluez_bus(&client, 12).await.unwrap();
        let battery = |address: &str| {
            bluetooth.devices.iter().find(|d| d.address == address).unwrap().battery
        };
        assert_eq!(battery("AC:80:0A:11:22:33"), Some(80));
        assert_eq!(battery("E4:17:D8:44:55:66"), None, "BlueZ has no Battery1 for it");
        let batteries = upower_bluetooth_batteries(&client).await;
        assert_eq!(
            batteries,
            std::collections::HashMap::from([("E4:17:D8:44:55:66".to_owned(), 45)]),
            "the laptop battery is a power supply"
        );
        let earbuds = bluetooth.devices.iter().find(|d| d.battery.is_some()).unwrap();
        assert_eq!(earbuds.status(), enzui_shell::tr!("shell-bluetooth-connected-battery", "arg0" => tr("shell-connected"), "arg1" => "80".to_owned()));
    }

    #[tokio::test]
    async fn bluetooth_distinguishes_stopped_bluez_from_missing_adapter() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let settings = SystemSettings {
            controls: crate::system_controls::SystemControls::fixture(root.path()),
            demo: false,
            writes_allowed: true,
            enzimos: std::sync::Arc::new(tokio::sync::OnceCell::new_with(Some(None))),
        };
        let absent = settings.bluetooth().await;
        assert!(absent.adapter.is_none());
        assert!(!absent.service_unavailable);

        std::fs::create_dir_all(root.path().join("class/bluetooth/hci0")).unwrap();
        let script = root.path().join("bluetoothctl");
        std::fs::write(&script, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let stopped = settings.bluetooth().await;
        assert!(stopped.adapter.is_none());
        assert!(stopped.service_unavailable);
    }
}
