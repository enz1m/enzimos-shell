use super::*;
use crate::system_controls::{Action, Failure};
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use std::time::Duration;

// polkit may ask an administrator for their password first.
const ADMIN_SECONDS: u64 = 120;
// NetworkManager's own Wi-Fi connect default allows time for association and DHCP.
const WIFI_WAIT: &str = "90";
const WIFI_LIMIT: Duration = Duration::from_secs(100);

impl SystemSettings {
    pub async fn apply(&self, request: &Request) -> Result<(), String> {
        if !self.allows(request) {
            return Err(tr("shell-system-changes-are-off-in-this-preview").into());
        }
        if self.demo {
            demo::apply(request);
            return Ok(());
        }
        let run = &self.controls;
        match request {
            Request::Proxy(config) => crate::network_proxy::apply(run, config).await,
            Request::HotspotStart { ssid, password } => hotspot::start(ssid, password).await,
            Request::HotspotStop(uuid) => hotspot::stop(uuid).await,
            Request::AgentRevokeIdentity(_)
            | Request::AgentRevokePermission { .. }
            | Request::AgentAppGrant { .. }
            | Request::AgentClearActivity => {
                let request = request.clone();
                tokio::task::spawn_blocking(move || match request {
                    Request::AgentRevokeIdentity(id) => crate::agent_center::revoke_credential(&id),
                    Request::AgentRevokePermission {
                        agent,
                        app,
                        function,
                    } => crate::agent_center::revoke_permission(&agent, &app, &function),
                    Request::AgentAppGrant { agent, app, grant } => {
                        crate::agent_center::set_app_grant(&agent, &app, grant)
                    }
                    _ => crate::agent_center::clear_activity(),
                })
                .await
                .map_err(|_| tr("shell-the-mcp-center-did-not-answer").to_owned())?
            }
            Request::DefaultApp { kind, id } => {
                let (kind, id) = (*kind, id.clone());
                tokio::task::spawn_blocking(move || crate::default_apps::set(kind, &id))
                    .await
                    .map_err(|_| tr("shell-the-default-could-not-be-changed").to_owned())?
            }
            Request::StartupApp {
                id,
                review,
                enabled,
                adding,
            } => {
                let (id, review, enabled, adding) = (id.clone(), review.clone(), *enabled, *adding);
                tokio::task::spawn_blocking(move || {
                    crate::startup_apps::Store::from_environment()?
                        .set(&id, &review, enabled, adding)
                })
                .await
                .map_err(|_| tr("shell-startup-settings-save-stopped").to_owned())?
            }
            Request::AppPermission { app, kind, allowed } => {
                crate::app_permissions::set(app, *kind, *allowed).await
            }
            Request::ScreenSharingRevoke(id) => {
                let id = id.clone();
                tokio::task::spawn_blocking(move || {
                    let path = crate::screencast_grants::path()
                        .ok_or_else(|| tr("shell-screen-sharing-grants-unavailable").to_owned())?;
                    let kept = crate::screencast_grants::revoke(&path, &id);
                    match crate::screencast_grants::session_path() {
                        Some(session) => crate::screencast_grants::revoke(&session, &id).and(kept),
                        None => kept,
                    }
                })
                .await
                .map_err(|_| tr("shell-screen-sharing-grants-unavailable").to_owned())?
            }
            Request::RestoreDisplay(previous) => {
                let previous = previous.clone();
                tokio::task::spawn_blocking(move || display::restore(&previous))
                    .await
                    .map_err(|_| tr("shell-display-change-stopped").to_owned())?
            }
            Request::Display(layout) => {
                let layout = layout.clone();
                // Hide chrome until the bar is placed on the settled output.
                let geometry_changes = {
                    let layout = layout.clone();
                    tokio::task::spawn_blocking(move || {
                        display::changes_geometry(&display::read(), &layout)
                    })
                    .await
                    .unwrap_or(false)
                };
                let shell = geometry_changes
                    .then(crate::compositor::Compositor::from_environment)
                    .and_then(Result::ok);
                if let Some(shell) = &shell {
                    shell.hide_chrome_for_rescale().await;
                }
                let applied = tokio::task::spawn_blocking(move || display::apply(&layout))
                    .await
                    .map_err(|_| tr("shell-display-change-stopped").to_owned());
                if let Some(shell) = &shell {
                    shell.rescale_finished().await;
                }
                applied?
            }
            Request::GameModeOption(key, value) => {
                let (key, value) = (*key, *value);
                tokio::task::spawn_blocking(move || crate::game_mode::preferences::set(key, value))
                    .await
                    .map_err(|_| tr("shell-gamemode-configuration-save-stopped").to_owned())?
            }
            Request::OutputVolume(_)
            | Request::OutputMute(_)
            | Request::InputVolume(_)
            | Request::InputMute(_)
                if run.tool("wpctl").is_none() && run.tool("pactl").is_some() =>
            {
                let (verb, target, value) = match request {
                    Request::OutputVolume(v) if *v <= 100 => {
                        ("set-sink-volume", "@DEFAULT_SINK@", format!("{v}%"))
                    }
                    Request::InputVolume(v) if *v <= 100 => {
                        ("set-source-volume", "@DEFAULT_SOURCE@", format!("{v}%"))
                    }
                    Request::OutputMute(m) => {
                        ("set-sink-mute", "@DEFAULT_SINK@", u8::from(*m).to_string())
                    }
                    Request::InputMute(m) => (
                        "set-source-mute",
                        "@DEFAULT_SOURCE@",
                        u8::from(*m).to_string(),
                    ),
                    _ => return Err(tr("shell-volume-is-outside-its-allowed-range").into()),
                };
                run.run("pactl", &[verb, target, &value]).await.map(drop)
            }
            Request::PlaybackVolume {
                index,
                client,
                percent,
            } => {
                if *percent > 100 {
                    return Err(tr("shell-volume-is-outside-its-allowed-range").into());
                }
                if !self.playback_streams().await.is_some_and(|streams| {
                    streams
                        .iter()
                        .any(|stream| stream.index == *index && stream.client == *client)
                }) {
                    return Err(tr("shell-playback-stream-ended").into());
                }
                run.run(
                    "pactl",
                    &[
                        "set-sink-input-volume",
                        &index.to_string(),
                        &format!("{percent}%"),
                    ],
                )
                .await
                .map(drop)
            }
            Request::OutputVolume(v) => run.apply(&Action::Volume(*v, false)).await,
            Request::OutputMute(m) => run.apply(&Action::Mute(*m)).await,
            Request::InputVolume(v) if *v <= 100 => run
                .run(
                    "wpctl",
                    &[
                        "set-volume",
                        "--limit",
                        "1.0",
                        "@DEFAULT_AUDIO_SOURCE@",
                        &format!("{v}%"),
                    ],
                )
                .await
                .map(drop),
            Request::InputVolume(_) => Err(tr("shell-volume-is-outside-its-allowed-range").into()),
            Request::InputMute(m) => run
                .run(
                    "wpctl",
                    &[
                        "set-mute",
                        "@DEFAULT_AUDIO_SOURCE@",
                        if *m { "1" } else { "0" },
                    ],
                )
                .await
                .map(drop),
            Request::MicrophoneCleanup(on) => {
                let command = if *on { "enable" } else { "disable" };
                self.tool(
                    "systemctl",
                    &["--user", command, "--now", MICROPHONE_CLEANUP_UNIT],
                    12,
                )
                .await
            }
            Request::AudioDevice(device) => run.apply(&Action::AudioDevice(device.clone())).await,
            Request::WifiRadio(on) => run.apply(&Action::Wifi(*on)).await,
            Request::VpnLock(on) => {
                let verb = if *on { "enable" } else { "disable" };
                self.tool("systemctl", &[verb, "--now", VPN_LOCK], ADMIN_SECONDS)
                    .await
            }
            Request::Vpn(uuid, on) => {
                let service = self.known_vpn(uuid).await?;
                if *on && matches!(service, VpnService::WireGuard | VpnService::OpenVpn) {
                    // A negative priority excludes the underlay's resolvers in both families.
                    self.tool(
                        "nmcli",
                        &[
                            "connection",
                            "modify",
                            "uuid",
                            uuid,
                            "ipv4.dns-priority",
                            "-100",
                            "ipv6.dns-priority",
                            "-100",
                        ],
                        ADMIN_SECONDS,
                    )
                    .await?;
                }
                self.tool(
                    "nmcli",
                    &[
                        "--wait",
                        "90",
                        "connection",
                        if *on { "up" } else { "down" },
                        "uuid",
                        uuid,
                    ],
                    100,
                )
                .await
            }
            Request::VpnRemove(uuid) => {
                self.known_vpn(uuid).await?;
                self.tool("nmcli", &["connection", "delete", "uuid", uuid], 10)
                    .await
            }
            Request::VpnRouteAll { uuid, all } => {
                self.known_vpn(uuid).await?;
                let never = if *all { "no" } else { "yes" };
                self.tool(
                    "nmcli",
                    &[
                        "connection",
                        "modify",
                        "uuid",
                        uuid,
                        "ipv4.never-default",
                        never,
                        "ipv6.never-default",
                        never,
                    ],
                    10,
                )
                .await
            }
            Request::VpnMetered { uuid, metered } => {
                self.known_vpn(uuid).await?;
                self.tool(
                    "nmcli",
                    &[
                        "connection",
                        "modify",
                        "uuid",
                        uuid,
                        "connection.metered",
                        if *metered { "yes" } else { "unknown" },
                    ],
                    10,
                )
                .await
            }
            Request::VpnUsername { uuid, name } => {
                self.known_vpn(uuid).await?;
                if !parse::valid_vpn_username(name) {
                    return Err(tr(
                        "shell-enter-a-sign-in-name-without-commas-equals-signs-or-backslashes",
                    )
                    .into());
                }
                let item = format!("username={}", name.trim());
                self.tool(
                    "nmcli",
                    &["connection", "modify", "uuid", uuid, "+vpn.data", &item],
                    10,
                )
                .await
            }
            Request::ConnectivityCheck => {
                self.tool("nmcli", &["networking", "connectivity", "check"], 30)
                    .await
            }
            Request::ConnectivityChecks(on) => {
                if self.connectivity().await.checks.is_none() {
                    return Err(tr("shell-this-system-has-no-internet-check-configured").into());
                }
                let args = [
                    "--system",
                    "set-property",
                    "org.freedesktop.NetworkManager",
                    "/org/freedesktop/NetworkManager",
                    "org.freedesktop.NetworkManager",
                    "ConnectivityCheckEnabled",
                    "b",
                    if *on { "true" } else { "false" },
                ];
                self.tool("busctl", &args, 30).await
            }
            Request::PortalSignIn => {
                // Only NetworkManager's own probe address, only while it
                // reports a portal, and only because the person asked.
                let connectivity = self.connectivity().await;
                let uri = connectivity
                    .sign_in()
                    .ok_or_else(|| tr("shell-this-network-does-not-ask-you-to-sign-in"))?
                    .to_owned();
                open_in_browser(&uri).await
            }
            Request::Bluetooth(on) => run.apply(&Action::Bluetooth(*on)).await,
            Request::BluetoothDevice(address, on) => {
                let known = self
                    .bluetooth()
                    .await
                    .devices
                    .iter()
                    .any(|d| d.address == *address);
                if !known {
                    return Err(tr("shell-that-device-is-no-longer-paired").into());
                }
                // Headsets and speakers often take several seconds to connect.
                self.tool(
                    "bluetoothctl",
                    &[if *on { "connect" } else { "disconnect" }, address],
                    20,
                )
                .await
            }
            Request::PowerProfile(profile) => {
                let current = self
                    .power_profiles()
                    .await
                    .ok_or_else(|| tr("shell-power-profiles-are-not-available"))?;
                if !current.available.contains(profile) {
                    return Err(tr("shell-that-power-mode-is-not-offered-on-this-computer").into());
                }
                for (service, path, interface) in PROFILE_SERVICES {
                    let args = [
                        "--system",
                        "set-property",
                        service,
                        path,
                        interface,
                        "ActiveProfile",
                        "s",
                        profile,
                    ];
                    if run.run("busctl", &args).await.is_ok() {
                        return Ok(());
                    }
                }
                Err(tr("shell-the-power-mode-could-not-be-changed").into())
            }
            Request::DefaultPrinter(name) => {
                let known = self
                    .printers()
                    .await
                    .printers
                    .iter()
                    .any(|p| p.name == *name);
                if !known {
                    return Err(tr("shell-that-printer-is-no-longer-available").into());
                }
                run.run("lpoptions", &["-d", name]).await.map(drop)
            }
            Request::WifiJoin {
                ssid,
                password,
                hidden,
                enterprise: Some(enterprise),
                ..
            } => {
                self.join_enterprise(ssid, enterprise, password.as_ref(), *hidden)
                    .await
            }
            Request::WifiJoin {
                ssid,
                password,
                hidden,
                enterprise: None,
                wpa3: true,
                ..
            } => {
                self.join_chosen(ssid, password.as_ref(), *hidden, Some("sae"))
                    .await
            }
            // A hidden network's security is the one the person chose, never
            // one read from a saved profile.
            Request::WifiJoin {
                ssid,
                password,
                hidden: true,
                enterprise: None,
                wpa3: false,
                ..
            } => {
                let security = password.as_ref().map(|_| "wpa-psk");
                self.join_chosen(ssid, password.as_ref(), true, security)
                    .await
            }
            Request::WifiJoin {
                ssid,
                password,
                hidden: false,
                enterprise: None,
                wpa3: false,
                security,
            } => {
                let security = security.unwrap_or(if password.is_some() {
                    WifiSecurity::Personal
                } else {
                    WifiSecurity::Open
                });
                self.join(ssid, password.as_ref(), security).await
            }
            Request::Ipv4 { connection, manual } => {
                let (by, key) = self.known_connection(connection).await?;
                let manual = manual.as_ref().map(ManualIpv4::validated).transpose()?;
                let (method, address, gateway) = match &manual {
                    Some(m) => ("manual", m.address.as_str(), m.gateway.as_str()),
                    None => ("auto", "", ""),
                };
                let mut args = vec![
                    "connection",
                    "modify",
                    by,
                    &key,
                    "ipv4.method",
                    method,
                    "ipv4.addresses",
                    address,
                    "ipv4.gateway",
                    gateway,
                ];
                // Manual addressing skips DHCP DNS. Keep the current servers unless the profile
                // already specifies them.
                let network = self.network().await;
                let current_dns = manual
                    .as_ref()
                    .and_then(|_| {
                        network
                            .interfaces
                            .iter()
                            .find(|i| i.connection == *connection)
                    })
                    .filter(|i| i.profile.as_ref().is_none_or(|p| p.dns.is_empty()))
                    .and_then(|i| i.details.as_ref())
                    .map(|details| {
                        details
                            .dns
                            .iter()
                            .filter(|server| server.parse::<std::net::Ipv4Addr>().is_ok())
                            .take(4)
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(",")
                    })
                    .filter(|servers| !servers.is_empty());
                if let Some(servers) = &current_dns {
                    args.extend(["ipv4.dns", servers.as_str()]);
                }
                self.tool("nmcli", &args, 10).await?;
                // A new address needs the connection brought up again.
                self.tool("nmcli", &["--wait", "20", "connection", "up", by, &key], 25)
                    .await
            }
            Request::Ipv6 { connection, config } => {
                let (by, key) = self.known_connection(connection).await?;
                let config = config.validated().map_err(|(_, error)| error)?;
                let settings = config.nm_settings();
                let mut args = vec!["connection", "modify", by, &key];
                for (name, value) in &settings {
                    args.extend([*name, value.as_str()]);
                }
                self.tool("nmcli", &args, 10).await?;
                self.tool("nmcli", &["--wait", "20", "connection", "up", by, &key], 25)
                    .await
            }
            Request::Wired8021x {
                device,
                connection,
                security,
                secret,
            } => {
                self.wired_8021x(device, connection, security.as_ref(), secret.as_ref())
                    .await
            }
            Request::BluetoothAudioProfile { address, profile } => {
                self.bluetooth_audio_profile(address, *profile).await
            }
            Request::Forget(ssid, security) => {
                // Delete by Wi-Fi profile UUID because a VPN can share the same name.
                let network = self.network().await;
                if ssid.is_empty() || network.wifi.iter().any(|profile| {
                    profile.joins(ssid, *security)
                        && (profile.ssid.is_none() || profile.security.is_none())
                }) {
                    return Err(tr("shell-forget-failed").into());
                }
                let profiles = wifi_profiles(&network, ssid, *security);
                if profiles.is_empty() {
                    return Err(tr("shell-that-connection-is-no-longer-saved").into());
                }
                for uuid in profiles {
                    self.tool("nmcli", &["connection", "delete", "uuid", &uuid], 10)
                        .await?;
                }
                Ok(())
            }
            Request::WifiDisconnect => {
                let network = self.network().await;
                let device = network
                    .interfaces
                    .iter()
                    .find(|i| i.kind == InterfaceKind::Wifi && i.state == LinkState::Connected)
                    .ok_or_else(|| tr("shell-wi-fi-is-not-connected"))?;
                self.tool("nmcli", &["device", "disconnect", &device.device], 10)
                    .await
            }
            Request::Airplane(on) => {
                // Remembers whether Bluetooth was on, so leaving airplane mode
                // restores it rather than leaving it off.
                let marker = std::env::var_os("XDG_RUNTIME_DIR")
                    .map(|d| std::path::PathBuf::from(d).join("enzui-airplane-bluetooth"));
                let bluetooth = self.bluetooth().await.adapter;
                self.tool(
                    "nmcli",
                    &["radio", "all", if *on { "off" } else { "on" }],
                    10,
                )
                .await?;
                match (on, bluetooth, marker) {
                    (true, Some(adapter), marker) if adapter.powered => {
                        if let Some(marker) = marker {
                            let _ = std::fs::write(marker, b"1");
                        }
                        let _ = run.apply(&Action::Bluetooth(false)).await;
                    }
                    (false, Some(_), Some(marker)) if marker.exists() => {
                        let _ = std::fs::remove_file(&marker);
                        let _ = run.apply(&Action::Bluetooth(true)).await;
                    }
                    _ => {}
                }
                Ok(())
            }
            Request::Trust {
                connection,
                trusted,
            } if let Some(backend) = self.enzimos().await => {
                let rows = backend
                    .query("network-trust")
                    .await
                    .map(|v| enzimos::trust_rows(&v))
                    .map_err(|r| r.message())?;
                let row = rows.iter().find(|r| r.connection == *connection);
                let mut by_name = rows.iter().filter(|r| r.active && r.name == *connection);
                let row = row
                    .or_else(|| {
                        let found = by_name.next()?;
                        by_name.next().is_none().then_some(found)
                    })
                    .ok_or_else(|| tr("shell-that-connection-is-no-longer-known"))?;
                let selection =
                    serde_json::json!({"connection": row.connection, "trusted": trusted});
                backend
                    .run(
                        25,
                        "network-trust-set",
                        Some(selection),
                        Duration::from_secs(180),
                    )
                    .await
                    .map(drop)
                    .map_err(|r| r.message())
            }
            Request::CriticalBattery {
                action,
                risk_acknowledged,
            } => {
                if !CRITICAL_ACTIONS.contains(&action.as_str()) {
                    return Err(tr("shell-unknown-battery-action").into());
                }
                let backend = self
                    .enzimos()
                    .await
                    .ok_or_else(|| enzimos::Refusal::Unavailable.message())?;
                let selection =
                    serde_json::json!({"action": action, "risk_acknowledged": risk_acknowledged});
                backend
                    .run(
                        28,
                        "battery-action-set",
                        Some(selection),
                        Duration::from_secs(180),
                    )
                    .await
                    .map(drop)
                    .map_err(|r| r.message())
            }
            Request::MemoryPolicy {
                mode,
                risk_acknowledged,
            } => {
                if !super::MEMORY_MODES.contains(&mode.as_str()) {
                    return Err(tr("shell-unknown-memory-protection-preset").into());
                }
                let backend = self
                    .enzimos()
                    .await
                    .ok_or_else(|| enzimos::Refusal::Unavailable.message())?;
                // The acknowledgement is required for Off and refused for the presets.
                let selection = serde_json::json!({"mode": mode, "risk_acknowledged": *risk_acknowledged && mode == "off"});
                backend
                    .run(
                        32,
                        "memory-policy-set",
                        Some(selection),
                        Duration::from_secs(180),
                    )
                    .await
                    .map(drop)
                    .map_err(|r| r.message())
            }
            Request::TemporaryStorage(mode) => {
                let backend = self
                    .enzimos()
                    .await
                    .ok_or_else(|| enzimos::Refusal::Unavailable.message())?;
                backend
                    .run(
                        33,
                        "tmp-storage-set",
                        Some(serde_json::json!({"mode": mode})),
                        Duration::from_secs(180),
                    )
                    .await
                    .map(drop)
                    .map_err(|r| r.message())
            }
            Request::HomeHistory(on) => {
                let backend = self
                    .enzimos()
                    .await
                    .ok_or_else(|| enzimos::Refusal::Unavailable.message())?;
                let selection = serde_json::json!({"enabled": on});
                backend
                    .run(
                        26,
                        "home-history-set",
                        Some(selection),
                        Duration::from_secs(180),
                    )
                    .await
                    .map(drop)
                    .map_err(|r| r.message())
            }
            Request::BackupSchedule(on) => {
                let backend = self
                    .enzimos()
                    .await
                    .ok_or_else(|| enzimos::Refusal::Unavailable.message())?;
                let selection = serde_json::json!({"enabled": on});
                match backend.run(27, "backup-schedule-set", Some(selection), Duration::from_secs(180)).await {
                    Ok(_) => Ok(()),
                    Err(enzimos::Refusal::Code(code)) if *on && code == "job-plan-changed" => Err(tr("shell-the-backup-setup-or-recovery-copy-confirmation-changed-review-the-destinatio").into()),
                    Err(refusal) => Err(refusal.message()),
                }
            }
            Request::Trust {
                connection,
                trusted,
            } => {
                let (by, key) = self.known_connection(connection).await?;
                let zone = if *trusted { "home" } else { "public" };
                self.tool(
                    "nmcli",
                    &["connection", "modify", by, &key, "connection.zone", zone],
                    10,
                )
                .await
            }
            Request::Metered {
                connection,
                metered,
            } => {
                let (by, key) = self.known_connection(connection).await?;
                // Only "unknown" hands the decision back to NetworkManager; an
                // explicit "no" keeps even a phone tether unmetered.
                let value = match metered {
                    None => "unknown",
                    Some(true) => "yes",
                    Some(false) => "no",
                };
                self.tool(
                    "nmcli",
                    &["connection", "modify", by, &key, "connection.metered", value],
                    10,
                )
                .await
            }
            Request::Dns {
                connection,
                servers,
            } => {
                let (by, key) = self.known_connection(connection).await?;
                let mut v4 = Vec::new();
                let mut v6 = Vec::new();
                for server in servers.iter().take(4) {
                    match server.parse::<std::net::IpAddr>() {
                        Ok(std::net::IpAddr::V4(ip)) => v4.push(ip.to_string()),
                        Ok(std::net::IpAddr::V6(ip)) => v6.push(ip.to_string()),
                        Err(_) => {
                            return Err(
                                tr!("shell-is-not-an-ip-address", "arg0" => server.clone()),
                            );
                        }
                    }
                }
                let custom = !servers.is_empty();
                let (v4, v6) = (v4.join(","), v6.join(","));
                let ignore = if custom { "yes" } else { "no" };
                self.tool(
                    "nmcli",
                    &[
                        "connection",
                        "modify",
                        by,
                        &key,
                        "ipv4.dns",
                        &v4,
                        "ipv6.dns",
                        &v6,
                        "ipv4.ignore-auto-dns",
                        ignore,
                        "ipv6.ignore-auto-dns",
                        ignore,
                    ],
                    10,
                )
                .await?;
                let device = self
                    .network()
                    .await
                    .interfaces
                    .into_iter()
                    .find(|i| i.connection == *connection)
                    .map(|i| i.device);
                if let Some(device) = device {
                    let _ = self
                        .tool("nmcli", &["device", "reapply", &device], 10)
                        .await;
                }
                Ok(())
            }
            Request::VpnAdd(spec) => {
                crate::vpn_manual::validate(spec).map_err(String::from)?;
                self.add_vpn(&crate::vpn_manual::profile(spec)).await
            }
            Request::VpnImport(path) => {
                use crate::vpn_profile::{Kind, MAX_PROFILE, imported_uuid, problem};
                let path = std::path::Path::new(path);
                let kind = Kind::from_path(path)
                    .ok_or_else(|| tr("shell-choose-a-wireguard-conf-or-openvpn-ovpn-file"))?;
                if !path.is_absolute() || !path.is_file() {
                    return Err(tr("shell-that-file-does-not-exist").into());
                }
                let metadata =
                    std::fs::metadata(path).map_err(|_| tr("shell-that-file-cannot-be-read"))?;
                if metadata.len() > MAX_PROFILE {
                    return Err(tr("shell-that-file-is-too-large-to-be-a-vpn-profile").into());
                }
                let text = std::fs::read_to_string(path)
                    .map_err(|_| tr("shell-that-file-is-not-a-text-vpn-profile"))?;
                if let Some(problem) = problem(kind, &text) {
                    return Err(problem);
                }
                if kind == Kind::Vpnc {
                    // NetworkManager's .pcf importer leaves required settings
                    // out; the profile becomes an ordinary Cisco IPsec VPN.
                    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("VPN");
                    let spec = crate::vpn_manual::from_pcf(&text, stem, |hex| {
                        std::process::Command::new("cisco-decrypt")
                            .arg(hex)
                            .stdin(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null())
                            .output()
                            .ok()
                            .filter(|o| o.status.success())
                            .and_then(|o| String::from_utf8(o.stdout).ok())
                            .map(|s| s.trim().to_owned())
                    })
                    .map_err(String::from)?;
                    crate::vpn_manual::validate(&spec).map_err(String::from)?;
                    return self.add_vpn(&crate::vpn_manual::profile(&spec)).await;
                }
                let file = path
                    .to_str()
                    .ok_or_else(|| tr("shell-that-file-name-is-not-valid-text"))?;
                let output = match self
                    .controls
                    .run_with(
                        "nmcli",
                        &["connection", "import", "type", kind.nm(), "file", file],
                        None,
                        Duration::from_secs(20),
                    )
                    .await
                {
                    Ok(output) => output,
                    Err(Failure::Rejected(line)) => return Err(explain("nmcli", &line)),
                    Err(Failure::Other(message)) => return Err(message),
                };
                // Disable NetworkManager autoconnect so imported tunnels start only on request.
                if kind == Kind::WireGuard {
                    let manual = tr("shell-vpn-imported-autostart-on");
                    let uuid = imported_uuid(&output).ok_or(manual)?;
                    self.tool(
                        "nmcli",
                        &[
                            "connection",
                            "modify",
                            "uuid",
                            &uuid,
                            "connection.autoconnect",
                            "no",
                        ],
                        10,
                    )
                    .await
                    .map_err(|_| manual)?;
                    let _ = self
                        .tool("nmcli", &["connection", "down", "uuid", &uuid], 10)
                        .await;
                }
                Ok(())
            }
            Request::Firewall(on) => {
                if *on
                    && let crate::platform::Firewall::Other(other) =
                        crate::platform::firewall(&self.controls).await
                {
                    return Err(tr!("shell-another-firewall-is-active", "arg0" => other));
                }
                let verb = if *on { "enable" } else { "disable" };
                self.tool("systemctl", &[verb, "--now", "firewalld.service"], 20)
                    .await
            }
            Request::BluetoothSearch => {
                self.bluetooth()
                    .await
                    .adapter
                    .filter(|a| a.powered)
                    .ok_or_else(|| tr("shell-turn-bluetooth-on-to-search-for-devices"))?;
                // Discovery lasts as long as the requesting client, so the
                // search is one bounded run rather than a background process.
                match run
                    .run_with(
                        "bluetoothctl",
                        &["--timeout", "10", "scan", "on"],
                        None,
                        Duration::from_secs(14),
                    )
                    .await
                {
                    Ok(_) | Err(Failure::Other(_)) => Ok(()),
                    Err(Failure::Rejected(line)) => Err(if line.is_empty() {
                        tr("shell-could-not-search-for-devices").into()
                    } else {
                        line
                    }),
                }
            }
            Request::BluetoothPair(address) => {
                super::pairing::pair(address, |prompt| {
                    prompt.answer(super::pairing::Answer::Reject);
                })
                .await
            }
            Request::BluetoothRemove(address) => {
                let known = self
                    .bluetooth()
                    .await
                    .devices
                    .iter()
                    .any(|d| d.address == *address);
                if !known {
                    return Err(tr("shell-that-device-is-no-longer-paired").into());
                }
                self.tool("bluetoothctl", &["remove", address], 10).await
            }
            Request::PrinterAdd(printer) => self.add_printer(printer).await,
            Request::PrinterRemove(name) => {
                self.known_printer(name).await?;
                crate::cups_admin::remove(name).await
            }
            Request::PrinterPause(name, paused) => {
                self.known_printer(name).await?;
                crate::cups_admin::set_paused(name, *paused).await
            }
            Request::JobCancel(id) => {
                // Only this account's own jobs are listed, and CUPS lets an
                // owner cancel them without an administrator.
                if !self.printers().await.jobs.iter().any(|job| job.id == *id) {
                    return Err(tr("shell-that-print-job-has-already-finished").into());
                }
                self.tool("cancel", &[id], 10).await
            }
            Request::PrinterTest(name) => {
                self.known_printer(name).await?;
                let page = [
                    "/usr/share/cups/data/default-testpage.pdf",
                    "/usr/share/cups/data/testprint",
                ]
                .into_iter()
                .find(|p| std::path::Path::new(p).is_file())
                .ok_or_else(|| tr("shell-no-test-page-is-installed"))?;
                self.tool("lp", &["-d", name, "-t", tr("shell-test-page"), page], 10)
                    .await
            }
            Request::Timezone(zone) => {
                if !self.clock().await.zones.contains(zone) {
                    return Err(tr("shell-unknown-time-zone").into());
                }
                self.tool("timedatectl", &["set-timezone", zone], ADMIN_SECONDS)
                    .await
            }
            Request::Hostname(name) => {
                if !valid_hostname(name) {
                    return Err(
                        tr("shell-use-letters-numbers-and-hyphens-up-to-63-characters").into(),
                    );
                }
                self.tool("hostnamectl", &["set-hostname", name], ADMIN_SECONDS)
                    .await
            }
            Request::Ntp(on) => {
                self.tool(
                    "timedatectl",
                    &["set-ntp", if *on { "true" } else { "false" }],
                    ADMIN_SECONDS,
                )
                .await
            }
            Request::SetTime(at) => {
                let at = at.format("%Y-%m-%d %H:%M:%S").to_string();
                self.tool("timedatectl", &["set-time", &at], ADMIN_SECONDS)
                    .await
            }
        }
    }
    async fn add_printer(&self, printer: &Discovered) -> Result<(), String> {
        let driver = match &printer.driver {
            Some((driver, _)) if crate::cups_admin::valid_device_uri(&printer.uri) => driver,
            Some(_) => return Err(tr("shell-printer-no-driver").into()),
            None if crate::cups_admin::valid_uri(&printer.uri) => "everywhere",
            None => {
                return Err(tr("shell-only-network-printers-that-support-ipp-can-be-added").into());
            }
        };
        let name = crate::cups_admin::display_name(&printer.name)
            .ok_or_else(|| tr("shell-that-printer-has-no-usable-name"))?;
        let queue = printer_queue_name(&name);
        static ADD: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _adding = ADD.lock().await;
        let (queue, first) = self.available_printer_queue(&queue).await?;
        crate::cups_admin::add_with_driver(&queue, &printer.uri, driver, &name).await?;
        if first {
            let _ = self.tool("lpoptions", &["-d", &queue], 10).await;
        }
        Ok(())
    }

    pub(super) async fn available_printer_queue(
        &self,
        queue: &str,
    ) -> Result<(String, bool), String> {
        use crate::cups_admin::LOCAL_SERVER;
        let listing = self
            .controls
            .run_with(
                "lpstat",
                &["-h", LOCAL_SERVER, "-a"],
                None,
                Duration::from_secs(5),
            )
            .await;
        let failed = || tr("shell-could-not-check-existing-print-queues").to_owned();
        let listing = match listing {
            Ok(listing) => listing,
            Err(Failure::Rejected(line)) if line == "lpstat: No destinations added." => {
                String::new()
            }
            Err(_) => return Err(failed()),
        };
        let destinations = self
            .controls
            .run_with(
                "lpstat",
                &["-h", LOCAL_SERVER, "-l", "-e"],
                None,
                Duration::from_secs(5),
            )
            .await
            .map_err(|_| failed())?;
        let exists = |queue: &str| {
            listing.lines().any(|line| {
                line.split_whitespace()
                    .next()
                    .is_some_and(|name| name.eq_ignore_ascii_case(queue))
            })
        };
        let kind = |queue: &str| {
            destinations.lines().find_map(|line| {
                let mut fields = line.split_whitespace();
                let name = fields.next()?;
                if name.eq_ignore_ascii_case(queue) {
                    fields.next()
                } else {
                    None
                }
            })
        };

        // The DNS-SD list can report a network entry even when the scheduler
        // already owns the same name. Ask the scheduler whether that queue is
        // temporary before treating the collision as discovery.
        let conflict = || tr("shell-that-print-queue-already-exists").to_owned();
        if kind(queue) == Some("permanent") {
            return Err(conflict());
        }
        let reserved_by_discovery = if exists(queue) {
            if !crate::cups_admin::is_temporary(queue).await {
                return Err(conflict());
            }
            true
        } else {
            match kind(queue) {
                Some("temporary" | "network") => true,
                Some(_) => return Err(conflict()),
                None => false,
            }
        };
        if reserved_by_discovery {
            let manual = format!("{queue}_Manual");
            if exists(&manual) || kind(&manual).is_some() {
                return Err(conflict());
            }
            return Ok((manual, false));
        }
        let first = listing.trim().is_empty() && destinations.trim().is_empty();
        Ok((queue.to_owned(), first))
    }

    /// Adds a VPN profile through NetworkManager's settings service on the
    /// system bus. Its group or pre-shared secret goes in the same call:
    /// given to `nmcli` it would sit on the command line, which every account
    /// on the computer can read from the process list.
    async fn add_vpn(&self, profile: &crate::vpn_manual::Profile<'_>) -> Result<(), String> {
        if !self.controls.uses_bus() {
            return Err(tr("shell-networkmanager-could-not-be-reached").into());
        }
        let system = crate::bus::system()
            .await
            .ok_or_else(|| tr("shell-networkmanager-could-not-be-reached"))?;
        let settings = (crate::vpn_manual::connection_settings(profile),);
        let proxy = zbus::Proxy::new(
            &system,
            "org.freedesktop.NetworkManager",
            "/org/freedesktop/NetworkManager/Settings",
            "org.freedesktop.NetworkManager.Settings",
        )
        .await
        .map_err(|_| tr("shell-networkmanager-could-not-be-reached"))?;
        let call = proxy.call_with_flags::<_, _, zbus::zvariant::OwnedObjectPath>(
            "AddConnection",
            zbus::proxy::MethodFlags::AllowInteractiveAuth.into(),
            &settings,
        );
        match tokio::time::timeout(Duration::from_secs(120), call).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(zbus::Error::MethodError(_, Some(detail), _))) => Err(explain("nmcli", &detail)),
            Ok(Err(_)) => Err(tr("shell-networkmanager-refused-the-vpn").into()),
            Err(_) => Err(tr("shell-networkmanager-did-not-answer").into()),
        }
    }
    async fn known_vpn(&self, uuid: &str) -> Result<VpnService, String> {
        self.network()
            .await
            .vpns
            .into_iter()
            .find(|v| v.uuid == uuid)
            .map(|v| v.vpn.map_or(VpnService::Other, |vpn| vpn.service))
            .ok_or_else(|| tr("shell-that-vpn-connection-no-longer-exists").into())
    }
    async fn tool(&self, name: &str, args: &[&str], seconds: u64) -> Result<(), String> {
        match self
            .controls
            .run_with(name, args, None, Duration::from_secs(seconds))
            .await
        {
            Ok(_) => Ok(()),
            Err(Failure::Rejected(line)) => Err(explain(name, &line)),
            Err(Failure::Other(message)) => Err(message),
        }
    }
    async fn join(
        &self,
        ssid: &str,
        password: Option<&Secret>,
        security: WifiSecurity,
    ) -> Result<(), String> {
        if ssid.is_empty() || ssid.len() > 32 {
            return Err(tr("shell-network-names-are-1-to-32-characters").into());
        }
        let network = self.network().await;
        if !network.access_points.iter().any(|p| p.is(ssid, security)) {
            return Err(tr("shell-that-network-is-out-of-range").into());
        }
        let saved = wifi_profiles(&network, ssid, security);
        if password.is_none() && let Some(uuid) = saved.first() {
            return self
                .controls
                .run_with(
                    "nmcli",
                    &["--wait", WIFI_WAIT, "connection", "up", "uuid", uuid],
                    None,
                    WIFI_LIMIT,
                )
                .await
                .map(|_| ())
                .map_err(wifi_join_error);
        }
        if ssid.starts_with('-') {
            // nmcli reads an argument starting with "-" as one of its own
            // options (a network called "-a" would be taken for --ask).
            return self.join_by_bus(&network, ssid, password, false).await;
        }
        if network.access_points.iter().any(|p| p.ssid == ssid && p.security() != security) {
            // nmcli would take the first access point with the name, whatever its security.
            let key_mgmt = password.map(|_| "wpa-psk");
            return self.join_chosen(ssid, password, false, key_mgmt).await;
        }
        let mut args = vec!["--wait", WIFI_WAIT, "--ask", "device", "wifi", "connect", ssid];
        // Give a first join its own profile name so cleanup cannot select a
        // connection that another client adds while activation is pending.
        let attempt = if saved.is_empty() {
            let name = new_uuid().ok_or_else(|| tr("shell-the-network-could-not-be-added"))?;
            Some(name)
        } else {
            None
        };
        if let Some(name) = &attempt {
            args.extend(["name", name]);
        }
        // nmcli --ask reads the key from standard input, so it never appears
        // in the process list.
        let input = password.map_or_else(|| "\n".into(), |p| format!("{}\n", p.0));
        let join = self.controls.run_with("nmcli", &args, Some(&input), WIFI_LIMIT);
        let activation = if self.controls.uses_bus()
            && password.is_some()
            && let Some(name) = attempt.as_deref()
            && let Some(system) = crate::bus::system().await
            && let Some(events) = nm_bus::watch_wifi_authentication(&system).await
        {
            tokio::select! {
                result = join => Ok(result),
                Some(uuid) = nm_bus::rejected_wifi_profile(&system, events, name) => Err(uuid),
            }
        } else {
            Ok(join.await)
        };
        let result = match activation {
            Ok(result) => result,
            Err(uuid) => {
                // nmcli can offer the original key again after stdin is closed.
                // Stop only the profile that NetworkManager associated with
                // this attempt, then let the user enter a new password.
                let _ = self.tool("nmcli", &["connection", "delete", "uuid", &uuid], 10).await;
                return Err(tr("shell-the-password-is-incorrect-or-the-network-did-not-answer").into());
            }
        };
        if let Some(name) = attempt
            && let Ok(uuid) = self.controls.run_with(
                "nmcli",
                &["--get-values", "connection.uuid", "connection", "show", "id", &name],
                None,
                Duration::from_secs(10),
            ).await
        {
            let uuid = uuid.trim();
            if password.is_some()
                && matches!(&result, Err(Failure::Rejected(line)) if bad_wifi_credentials(line))
            {
                let _ = self.tool("nmcli", &["connection", "delete", "uuid", uuid], 10).await;
            } else {
                // DHCP and command timeouts can happen after WPA succeeds.
                // Keep the profile and the key in NetworkManager for retries.
                let _ = self.tool(
                    "nmcli", &["connection", "modify", "uuid", uuid, "connection.id", ssid], 10,
                ).await;
            }
        }
        result.map(|_| ()).map_err(wifi_join_error)
    }
    async fn join_enterprise(
        &self,
        ssid: &str,
        enterprise: &Enterprise,
        password: Option<&Secret>,
        hidden: bool,
    ) -> Result<(), String> {
        if ssid.is_empty() || ssid.len() > 32 {
            return Err(tr("shell-network-names-are-1-to-32-characters").into());
        }
        let profile = enterprise.settings(password, false).map_err(|(_, message)| message)?;
        let network = self.network().await;
        if !hidden && !network.access_points.iter().any(|p| p.ssid == ssid) {
            return Err(tr("shell-that-network-is-out-of-range").into());
        }
        let mut settings = vec![("wifi-sec.key-mgmt", "wpa-eap".to_owned())];
        // Empty properties clear old values on edit. New profiles have no values to clear.
        settings.extend(profile.into_iter().filter(|(_, value)| !value.is_empty()));
        let input = password.map_or_else(String::new, |secret| enterprise.secrets(secret));
        let result = self
            .add_and_activate(ssid, hidden, &settings, &input, true)
            .await?;
        match result {
            Ok(_) => Ok(()),
            Err(Failure::Rejected(line))
                if line.to_lowercase().contains("timeout") || line.contains("secrets") =>
            {
                Err(
                    tr("shell-the-username-or-password-is-incorrect-or-the-network-did-not-answer")
                        .into(),
                )
            }
            Err(Failure::Rejected(line)) => Err(explain("nmcli", &line)),
            Err(Failure::Other(_)) => Err(tr(
                "shell-the-username-or-password-is-incorrect-or-the-network-did-not-answer",
            )
            .into()),
        }
    }
    /// Adds a profile for a network with the given security settings and
    /// activates exactly that profile with secrets read from standard input.
    async fn add_and_activate(
        &self,
        ssid: &str,
        hidden: bool,
        settings: &[(&str, String)],
        secrets: &str,
        enterprise: bool,
    ) -> Result<Result<String, Failure>, String> {
        let uuid = new_uuid().ok_or_else(|| tr("shell-the-network-could-not-be-added"))?;
        let mut add = vec![
            "connection",
            "add",
            "type",
            "wifi",
            "con-name",
            ssid,
            "ssid",
            ssid,
            "connection.uuid",
            &uuid,
        ];
        for (key, value) in settings {
            add.extend([*key, value.as_str()]);
        }
        if hidden {
            add.extend(["802-11-wireless.hidden", "yes"]);
        }
        if let Err(error) = self.tool("nmcli", &add, 10).await {
            // NetworkManager can keep a profile whose creation it reported as
            // failed.
            self.forget_profile(&uuid).await;
            return Err(error);
        }
        let result = self
            .controls
            .run_with(
                "nmcli",
                &[
                    "--wait",
                    "45",
                    "connection",
                    "up",
                    "uuid",
                    &uuid,
                    "passwd-file",
                    "/dev/stdin",
                ],
                Some(secrets),
                Duration::from_secs(55),
            )
            .await;
        if result.is_err() && (enterprise
            || matches!(&result, Err(Failure::Rejected(line)) if !secrets.is_empty() && bad_wifi_credentials(line)))
        {
            self.forget_profile(&uuid).await;
        }
        Ok(result)
    }
    async fn forget_profile(&self, uuid: &str) {
        let _ = self
            .tool("nmcli", &["connection", "delete", "uuid", uuid], 10)
            .await;
    }
    /// Joins with the security the person chose (`None` for an open
    /// network) through a new profile, so a saved profile for the same name
    /// with other security is never activated in its place. nmcli's `device
    /// wifi connect` reuses saved profiles and cannot choose SAE for a network
    /// missing from the scan.
    async fn join_chosen(
        &self,
        ssid: &str,
        password: Option<&Secret>,
        hidden: bool,
        key_mgmt: Option<&str>,
    ) -> Result<(), String> {
        if ssid.is_empty() || ssid.len() > 32 {
            return Err(tr("shell-network-names-are-1-to-32-characters").into());
        }
        let mut settings = Vec::new();
        let mut input = String::new();
        if let Some(key_mgmt) = key_mgmt {
            let password = password
                .filter(|p| p.0.chars().count() >= 8)
                .ok_or_else(|| tr("shell-at-least-8-characters"))?;
            if password.0.chars().any(char::is_control) {
                return Err(tr("shell-the-password-cannot-contain-line-breaks").into());
            }
            settings.push(("wifi-sec.key-mgmt", key_mgmt.to_owned()));
            input = format!("802-11-wireless-security.psk:{}\n", password.0);
        }
        let network = self.network().await;
        if !hidden && !network.access_points.iter().any(|p| p.ssid == ssid) {
            return Err(tr("shell-that-network-is-out-of-range").into());
        }
        match self
            .add_and_activate(ssid, hidden, &settings, &input, false)
            .await?
        {
            Ok(_) => Ok(()),
            Err(Failure::Rejected(line)) if key_mgmt.is_some() && bad_wifi_credentials(&line) => {
                Err(tr("shell-the-password-is-incorrect-or-the-network-did-not-answer").into())
            }
            Err(failure) => Err(wifi_join_error(failure)),
        }
    }
    /// Joins a network through NetworkManager's bus, for a name that
    /// nmcli would read as an option. The key stays out of the command line.
    async fn join_by_bus(
        &self,
        network: &Network,
        ssid: &str,
        password: Option<&Secret>,
        hidden: bool,
    ) -> Result<(), String> {
        let device = network
            .interfaces
            .iter()
            .find(|i| i.kind == InterfaceKind::Wifi)
            .ok_or_else(|| tr("shell-wi-fi-is-not-connected"))?
            .device
            .clone();
        let system = crate::bus::system()
            .await
            .filter(|_| self.controls.uses_bus())
            .ok_or_else(|| tr("shell-networkmanager-could-not-be-reached"))?;
        let manager = zbus::Proxy::new(
            &system,
            "org.freedesktop.NetworkManager",
            "/org/freedesktop/NetworkManager",
            "org.freedesktop.NetworkManager",
        )
        .await
        .map_err(|_| tr("shell-networkmanager-could-not-be-reached"))?;
        let device: zbus::zvariant::OwnedObjectPath = manager
            .call("GetDeviceByIpIface", &(device.as_str(),))
            .await
            .map_err(|_| tr("shell-wi-fi-is-not-connected"))?;
        use iced::futures::StreamExt;
        let device_proxy = nm_bus::proxy(
            &system,
            device.as_str(),
            "org.freedesktop.NetworkManager.Device",
        )
        .await
        .ok_or_else(|| tr("shell-wi-fi-is-not-connected"))?;
        // Subscribe before activation to catch fast terminal failures that ActiveConnection
        // reports only as disconnects.
        let mut changes = device_proxy.receive_signal("StateChanged").await
            .map_err(|_| tr("shell-wi-fi-is-not-connected"))?;
        let settings = (
            wifi_settings(ssid, password.map(|p| p.0.as_str()), hidden),
            &device,
            zbus::zvariant::ObjectPath::from_static_str_unchecked("/"),
        );
        let (profile, active): (
            zbus::zvariant::OwnedObjectPath,
            zbus::zvariant::OwnedObjectPath,
        ) = manager
            .call_with_flags(
                "AddAndActivateConnection",
                zbus::proxy::MethodFlags::AllowInteractiveAuth.into(),
                &settings,
            )
            .await
            .map_err(|_| tr("shell-networkmanager-refused-the-network"))?
            .ok_or_else(|| tr("shell-networkmanager-refused-the-network"))?;
        let state = async {
            let active = zbus::proxy::Builder::<zbus::Proxy<'_>>::new(&system)
                .destination("org.freedesktop.NetworkManager")?
                .path(active.as_str())?
                .interface("org.freedesktop.NetworkManager.Connection.Active")?
                .cache_properties(zbus::proxy::CacheProperties::No)
                .build()
                .await?;
            if matches!(active.get_property::<u32>("State").await, Ok(2)) {
                return Ok(Some((100, 0)));
            }
            while let Some(message) = changes.next().await {
                let states @ (state, _, reason): (u32, u32, u32) = message.body().deserialize()?;
                if password.is_some()
                    && nm_bus::wifi_retries_authentication(states)
                    && matches!(active.get_property::<u32>("State").await, Ok(1))
                    && let Ok(current) = device_proxy.get_property::<zbus::zvariant::OwnedObjectPath>("ActiveConnection").await
                    && current.as_str() == active.path().as_str()
                {
                    return Ok(Some((state, reason)));
                }
                // Ignore terminal events for an earlier activation on this
                // adapter while the connection we requested is still pending.
                if matches!(state, 100 | 120) {
                    let activation = active.get_property::<u32>("State").await;
                    if matches!((state, activation), (100, Ok(2)) | (120, Ok(4) | Err(_))) {
                        return Ok(Some((state, reason)));
                    }
                }
            }
            Ok::<_, zbus::Error>(None)
        };
        match tokio::time::timeout(WIFI_LIMIT, state).await {
            // NMDeviceState and NMDeviceStateReason from StateChanged.
            Ok(Ok(Some((100, _)))) => Ok(()),
            Ok(Ok(Some((120, 5 | 6 | 15..=17)))) => Err(wifi_address_error().into()),
            // NO_SECRETS or a request for fresh credentials. Only the profile
            // returned by AddAndActivateConnection belongs to this attempt.
            Ok(Ok(Some((120, 7) | (60, 8 | 11)))) if password.is_some() => {
                if let Ok(profile) = zbus::Proxy::new(
                    &system,
                    "org.freedesktop.NetworkManager",
                    profile.as_str(),
                    "org.freedesktop.NetworkManager.Settings.Connection",
                )
                .await
                {
                    let _ = profile.call::<_, _, ()>("Delete", &()).await;
                }
                Err(tr("shell-the-password-is-incorrect-or-the-network-did-not-answer").into())
            }
            _ => Err(tr("shell-the-network-did-not-answer").into()),
        }
    }
    /// Stores 802.1X sign-in on a wired link's profile, creating one for a
    /// link that has none, and activates it with the secret on standard
    /// input. A profile created here is removed again when it fails.
    async fn wired_8021x(
        &self,
        device: &str,
        connection: &str,
        security: Option<&Wired8021x>,
        secret: Option<&Secret>,
    ) -> Result<(), String> {
        let present = self
            .network()
            .await
            .interfaces
            .iter()
            .any(|i| i.device == device && i.kind == InterfaceKind::Ethernet);
        if !present || device.starts_with('-') {
            return Err(tr("shell-wired-adapter-gone").into());
        }
        let stored = if connection.is_empty() {
            None
        } else {
            // Only a wired profile is changed, whatever the form was opened on.
            let fields = self
                .controls
                .run(
                    "nmcli",
                    &["-t", "-f", "connection.type,802-1x.eap", "connection", "show", "uuid", connection],
                )
                .await
                .map_err(|_| tr("shell-that-connection-is-no-longer-active"))?;
            let field = |name: &str| {
                fields
                    .lines()
                    .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
                    .map(str::trim)
                    .unwrap_or_default()
                    .to_owned()
            };
            if field("connection.type") != "802-3-ethernet" {
                return Err(tr("shell-that-connection-is-no-longer-active").into());
            }
            Some(field("802-1x.eap"))
        };
        let Some(security) = security else {
            if stored.as_deref().is_none_or(str::is_empty) {
                return Ok(());
            }
            self.tool(
                "nmcli",
                &["connection", "modify", "uuid", connection, "remove", "802-1x"],
                10,
            )
            .await?;
            return self
                .tool("nmcli", &["--wait", "20", "connection", "up", "uuid", connection, "ifname", device], 25)
                .await;
        };
        let keep = stored.as_deref() == Some(security.eap.nm());
        let settings = security.settings(secret, keep).map_err(|(_, error)| error)?;
        let created = connection.is_empty();
        let uuid = if created {
            new_uuid().ok_or_else(|| tr("shell-the-network-could-not-be-added"))?
        } else {
            connection.to_owned()
        };
        let name = format!("{device} 802.1X");
        let mut args = if created {
            vec![
                "connection", "add", "type", "ethernet", "ifname", device, "con-name", &name,
                "connection.uuid", &uuid, "connection.autoconnect-priority", "10",
            ]
        } else {
            vec!["connection", "modify", "uuid", &uuid]
        };
        for (key, value) in &settings {
            args.extend([*key, value.as_str()]);
        }
        if let Err(error) = self.tool("nmcli", &args, 10).await {
            if created {
                self.forget_profile(&uuid).await;
            }
            return Err(error);
        }
        let secret = secret.filter(|s| !s.0.is_empty());
        let mut up = vec!["--wait", "45", "connection", "up", "uuid", &uuid, "ifname", device];
        let input = secret.map(|secret| security.secrets(secret));
        if input.is_some() {
            up.extend(["passwd-file", "/dev/stdin"]);
        }
        let result = self
            .controls
            .run_with("nmcli", &up, input.as_deref(), Duration::from_secs(55))
            .await;
        if result.is_err() && created {
            self.forget_profile(&uuid).await;
        }
        match result {
            Ok(_) => Ok(()),
            Err(Failure::Rejected(line))
                if !line.to_lowercase().contains("timeout") && !line.contains("ecrets") =>
            {
                Err(explain("nmcli", &line))
            }
            Err(_) => Err(tr(
                "shell-the-username-or-password-is-incorrect-or-the-network-did-not-answer",
            )
            .into()),
        }
    }
    /// Sets a connected Bluetooth device's PipeWire profile, checking that
    /// the device listed is still the one with this address.
    async fn bluetooth_audio_profile(
        &self,
        address: &str,
        profile: crate::bluetooth_audio::Profile,
    ) -> Result<(), String> {
        let gone = || String::from(tr("shell-bluetooth-audio-device-gone"));
        let dump = self.controls.run("pw-dump", &[]).await?;
        let device = crate::bluetooth_audio::parse_dump(&dump)
            .into_iter()
            .find(|d| d.address.eq_ignore_ascii_case(address))
            .ok_or_else(gone)?;
        let index = device.index(profile).ok_or_else(gone)?.to_string();
        let id = device.id.to_string();
        let inspection = self.controls.run("wpctl", &["inspect", &id]).await?;
        if !crate::audio_devices::property(&inspection, "api.bluez5.address")
            .is_some_and(|a| a.eq_ignore_ascii_case(address))
        {
            return Err(gone());
        }
        self.controls
            .run("wpctl", &["set-profile", &id, &index])
            .await
            .map(drop)
    }
    /// How `nmcli` names the profile in use under `name`: by UUID when it is
    /// known, since several profiles can share a name and `modify id` would
    /// change whichever comes first.
    async fn known_connection(&self, name: &str) -> Result<(&'static str, String), String> {
        let network = self.network().await;
        if let Some(interface) = network.interfaces.iter().find(|i| i.connection == name) {
            return Ok(if interface.connection_uuid.is_empty() {
                ("id", name.to_owned())
            } else {
                ("uuid", interface.connection_uuid.clone())
            });
        }
        let vpns: Vec<_> = network.vpns.iter().filter(|v| v.name == name).collect();
        match vpns.as_slice() {
            [vpn] => Ok(("uuid", vpn.uuid.clone())),
            [] => Err(tr("shell-that-connection-is-no-longer-active").into()),
            // A shared name cannot identify one VPN profile unambiguously.
            _ => Err(tr("shell-several-connections-share-that-name").into()),
        }
    }
    async fn known_printer(&self, name: &str) -> Result<(), String> {
        if self
            .printers()
            .await
            .printers
            .iter()
            .any(|p| p.name == name)
        {
            Ok(())
        } else {
            Err(tr("shell-that-printer-is-no-longer-available").into())
        }
    }
}

fn valid_hostname(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

/// A CUPS queue name from a printer's display name.
pub fn printer_queue_name(name: &str) -> String {
    let queue: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    if queue.is_empty() {
        tr("shell-printer").into()
    } else {
        queue
    }
}

// Reap slow browser startup asynchronously; report only immediate handler failures.
async fn open_in_browser(uri: &str) -> Result<(), String> {
    let mut child = tokio::process::Command::new("/usr/bin/gio")
        .args(["open", uri])
        .current_dir("/")
        .env_remove("XDG_ACTIVATION_TOKEN")
        .env_remove("DESKTOP_STARTUP_ID")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(
            |error| tr!("shell-could-not-open-the-sign-in-page-2", "arg0" => format!("{:}", error)),
        )?;
    match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(_)) => Err(tr("shell-no-browser-could-open-the-sign-in-page").into()),
        Ok(Err(error)) => {
            Err(tr!("shell-could-not-open-the-sign-in-page-2", "arg0" => format!("{:}", error)))
        }
        Err(_) => {
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
            Ok(())
        }
    }
}

fn bad_wifi_credentials(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    line.contains("secrets were required")
        || line.contains("invalid passphrase")
        || line.contains("802-11-wireless-security.psk")
}

// SystemControls runs nmcli with LC_ALL=C. Named activation failures
// distinguish authentication from DHCP without inspecting the profile's key.
fn wifi_join_error(failure: Failure) -> String {
    match failure {
        Failure::Rejected(line) => {
            let lower = line.to_ascii_lowercase();
            if lower.contains("ip configuration could not be reserved")
                || lower.contains("ip configuration expired")
                || lower.contains("dhcp client")
            {
                wifi_address_error().into()
            } else if lower.contains("timeout") {
                tr("shell-the-network-did-not-answer").into()
            } else {
                explain("nmcli", &line)
            }
        }
        Failure::Other(message) => message,
    }
}

fn explain(tool: &str, line: &str) -> String {
    let lower = line.to_lowercase();
    if lower.contains("secrets were required")
        || lower.contains("802-11-wireless-security.psk")
        || lower.contains("invalid passphrase")
    {
        tr("shell-the-password-is-incorrect").into()
    } else if lower.contains("not authorized")
        || lower.contains("interactive authentication required")
        || lower.contains("forbidden")
    {
        tr("shell-you-are-not-allowed-to-change-this-an-administrator-must-approve-it").into()
    } else if lower.contains("vpn")
        && (lower.contains("plugin") || lower.contains("service") && lower.contains("not"))
        && (lower.contains("not") || lower.contains("fail"))
    {
        tr("shell-the-vpn-software-for-this-profile-is-not-installed").into()
    } else if lower.contains("user canceled")
        || lower.contains("no agents were available")
        || lower.contains("secrets were required, but not provided") && lower.contains("vpn")
    {
        tr("shell-the-connection-needs-a-password-or-key-it-was-not-entered").into()
    } else if tool == "gio" && (lower.contains("not supported") || lower.contains("no application"))
    {
        tr("shell-no-web-browser-is-set-up-to-open-the-sign-in-page").into()
    } else if lower.contains("vpn") && lower.contains("activation failed") {
        // Not the plugin's own text: it can name servers and addresses.
        tr("shell-the-vpn-did-not-connect-check-the-profile-and-your-sign-in-details").into()
    } else if tool == "nmcli" && lower.contains("timeout was reached") {
        tr("shell-the-check-for-internet-access-did-not-answer-in-time-the-network-may-still-b")
            .into()
    } else if lower.contains("no network with ssid") {
        tr("shell-that-network-is-out-of-range").into()
    } else if tool == "bluetoothctl"
        && (lower.contains("authenticationfailed") || lower.contains("authentication"))
    {
        tr("shell-pairing-was-rejected-put-the-device-in-pairing-mode-and-try-again").into()
    } else if matches!(tool, "timedatectl" | "hostnamectl") && lower.contains("timed out") {
        tr("shell-administrator-authorization-timed-out").into()
    } else if line.is_empty() {
        tr!("shell-could-not-complete-the-change", "arg0" => tool.to_owned())
    } else {
        line.trim_start_matches("Error: ").to_owned()
    }
}

/// The UUIDs of the saved profiles for the Wi-Fi network `ssid` with that security.
fn wifi_profiles(network: &Network, ssid: &str, security: WifiSecurity) -> Vec<String> {
    network
        .wifi
        .iter()
        .filter(|c| c.joins(ssid, security))
        .map(|c| c.uuid.clone())
        .collect()
}

/// A random profile UUID from the kernel, so a profile added with `nmcli` is
/// then named by it rather than by a name another profile may share.
fn new_uuid() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/uuid")
        .ok()
        .map(|uuid| uuid.trim().to_owned())
        .filter(|uuid| uuid.len() == 36)
}

/// The settings `AddAndActivateConnection` takes for a personal network:
/// the name as bytes, and WPA2/WPA3 personal when there is a key.
fn wifi_settings(
    ssid: &str,
    key: Option<&str>,
    hidden: bool,
) -> std::collections::HashMap<
    &'static str,
    std::collections::HashMap<&'static str, zbus::zvariant::OwnedValue>,
> {
    use std::collections::HashMap;
    use zbus::zvariant::{OwnedValue, Value};
    let owned = |value: Value<'_>| OwnedValue::try_from(value).expect("plain values convert");
    let mut connection = HashMap::new();
    connection.insert("id", owned(Value::from(ssid)));
    connection.insert("type", owned(Value::from("802-11-wireless")));
    let mut wireless = HashMap::new();
    wireless.insert("ssid", owned(Value::from(ssid.as_bytes().to_vec())));
    wireless.insert("mode", owned(Value::from("infrastructure")));
    if hidden {
        wireless.insert("hidden", owned(Value::from(true)));
    }
    let mut settings = HashMap::from([("connection", connection), ("802-11-wireless", wireless)]);
    if let Some(key) = key {
        let mut security = HashMap::new();
        security.insert("key-mgmt", owned(Value::from("wpa-psk")));
        security.insert("psk", owned(Value::from(key)));
        settings.insert("802-11-wireless-security", security);
    }
    settings
}
