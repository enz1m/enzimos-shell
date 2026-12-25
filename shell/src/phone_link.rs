//! Phone companion control in the current user's graphical session.

use crate::notifications::memory;
use crate::system_controls::SystemControls;
use enzimos_phone_client::{ControlRequest, Reply};
use iced::futures::{SinkExt, channel::mpsc};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::{fmt, os::fd::OwnedFd, path::Path, time::Duration};
use tokio::io::unix::AsyncFd;

pub use enzimos_phone_client::ControlRequest as Request;

#[derive(Clone, Deserialize, Default)]
pub struct Battery {
    pub level: u8,
    pub charging: bool,
}

#[derive(Clone, Deserialize, Default)]
pub struct Device {
    pub device_id: String,
    pub name: String,
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub needs_pairing: bool,
    pub battery: Option<Battery>,
    #[serde(default)]
    pub permissions: Map<String, Value>,
}

#[derive(Clone, Deserialize, Default)]
pub struct Pending {
    pub name: String,
    pub code: String,
}

#[derive(Clone, Deserialize, Default)]
pub struct Session {
    pub session_id: String,
    #[serde(default)]
    pub desktop_id: Option<String>,
    pub app_name: Option<String>,
    pub device_name: Option<String>,
    #[serde(default)]
    pub streaming: bool,
}

/// What a phone sees or controls on this computer now.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct View {
    pub id: String,
    pub kind: ViewKind,
    pub device_name: String,
    pub app_name: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewKind {
    Desktop,
    Control,
    App,
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub running: bool,
    pub installed: bool,
    pub devices: Vec<Device>,
    pub pending: Vec<Pending>,
    pub sessions: Vec<Session>,
    pub settings: Map<String, Value>,
    pub schema: Vec<Value>,
}

impl fmt::Debug for Snapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PhoneSnapshot")
            .field("running", &self.running)
            .field("devices", &self.devices.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Presence {
    pub connected: usize,
    pub paired: usize,
    pub battery: Option<u8>,
    /// The connected phone's name, when only one is connected.
    pub name: Option<String>,
}

pub fn available() -> bool {
    service_installed() || enzimos_phone_client::socket_path().is_some_and(|path| path.exists())
}

pub fn service_installed() -> bool {
    Path::new("/usr/lib/systemd/user/enzimos-phone-link.service").is_file()
}

pub fn can_control_service() -> bool {
    service_installed() && crate::desktop_session::mode() == crate::desktop_session::Mode::Installed
}

pub async fn command(request: Request) -> Result<Reply, String> {
    let path =
        enzimos_phone_client::socket_path().ok_or("Phone Link is unavailable in this session")?;
    let reply = enzimos_phone_client::request(&path, &request)
        .await
        .map_err(|error| error.to_string())?;
    if reply.0["ok"] == true {
        Ok(reply)
    } else {
        Err(reply.0["error"]
            .as_str()
            .unwrap_or("The phone request was refused")
            .to_owned())
    }
}

pub async fn snapshot() -> Result<Snapshot, String> {
    let path =
        enzimos_phone_client::socket_path().ok_or("Phone Link is unavailable in this session")?;
    let devices = match enzimos_phone_client::request(&path, &ControlRequest::Devices).await {
        Ok(reply) => reply,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(Snapshot {
                installed: service_installed(),
                ..Snapshot::default()
            });
        }
        Err(error) => return Err(error.to_string()),
    };
    let (settings, pending, sessions) = tokio::try_join!(
        command(Request::SettingsGet),
        command(Request::Pending),
        command(Request::Sessions)
    )?;
    Ok(Snapshot {
        running: true,
        installed: service_installed(),
        devices: decode_list(&devices.0, "devices")?,
        pending: decode_list(&pending.0, "pending")?,
        sessions: decode_list(&sessions.0, "sessions")?,
        settings: settings.0["settings"]
            .as_object()
            .cloned()
            .ok_or("Invalid phone settings")?,
        schema: settings.0["schema"]
            .as_array()
            .cloned()
            .ok_or("Invalid phone settings schema")?,
    })
}

fn decode_list<T: serde::de::DeserializeOwned>(
    reply: &Value,
    name: &str,
) -> Result<Vec<T>, String> {
    if reply["ok"] != true || !reply[name].as_array().is_some_and(|list| list.len() <= 256) {
        return Err("Invalid phone host reply".into());
    }
    serde_json::from_value(reply[name].clone()).map_err(|_| "Invalid phone host data".into())
}

pub async fn presence() -> Option<Presence> {
    let reply = command(Request::Devices).await.ok()?;
    let devices: Vec<Device> = decode_list(&reply.0, "devices").ok()?;
    let mut connected = devices.iter().filter(|phone| phone.connected);
    let name = match (connected.next(), connected.next()) {
        (Some(phone), None) => crate::network_connectivity::shown_name(&phone.name),
        _ => None,
    };
    Some(Presence {
        name,
        paired: devices.len(),
        connected: devices.iter().filter(|phone| phone.connected).count(),
        battery: devices
            .iter()
            .find(|phone| phone.connected)
            .and_then(|phone| phone.battery.as_ref())
            .map(|battery| battery.level.min(100)),
    })
}

/// Desktop IDs of the apps that phones have open.
pub async fn open_apps() -> Vec<String> {
    let reply = tokio::time::timeout(Duration::from_secs(1), command(Request::Sessions)).await;
    let Ok(Ok(reply)) = reply else {
        return Vec::new();
    };
    decode_list::<Session>(&reply.0, "sessions")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|session| session.desktop_id)
        .collect()
}

/// Every change to what phones see or control here.
pub fn views() -> iced::Subscription<Vec<View>> {
    iced::Subscription::run(|| {
        iced::stream::channel(4, async |output| {
            if let Some(path) = enzimos_phone_client::socket_path() {
                follow_views(&path, output).await;
            }
        })
    })
}

async fn follow_views(path: &Path, mut output: mpsc::Sender<Vec<View>>) {
    let mut shown = Vec::new();
    loop {
        let started = host_starts(path);
        if let Ok(mut events) = enzimos_phone_client::watch(path).await {
            while let Ok(event) = events.next().await {
                if !matches!(event.as_str(), "watching" | "resync" | "views_changed") {
                    continue;
                }
                let Ok(views) = current_views(path).await else {
                    break;
                };
                if views != shown {
                    shown.clone_from(&views);
                    if output.send(views).await.is_err() {
                        return;
                    }
                }
            }
        } else {
            if !std::mem::take(&mut shown).is_empty() && output.send(Vec::new()).await.is_err() {
                return;
            }
            match started {
                Ok(started) if memory::wake(&started).await.is_ok() => {}
                _ => tokio::time::sleep(Duration::from_secs(30)).await,
            }
        }
        // The host creates its socket a moment before it answers there.
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Wakes when something appears where the host puts its socket.
fn host_starts(path: &Path) -> std::io::Result<AsyncFd<OwnedFd>> {
    let folder = path.parent().unwrap_or(path);
    memory::watch_entries(folder)
        .or_else(|_| memory::watch_entries(folder.parent().unwrap_or(folder)))
}

async fn current_views(path: &Path) -> Result<Vec<View>, String> {
    let reply = enzimos_phone_client::request(path, &ControlRequest::Sessions)
        .await
        .map_err(|error| error.to_string())?;
    let mut views = decode_views(&reply.0)?;
    for view in &mut views {
        view.device_name = shown_phone(&view.device_name);
    }
    Ok(views)
}

pub(crate) fn shown_phone(name: &str) -> String {
    crate::network_connectivity::shown_name(name)
        .unwrap_or_else(|| crate::i18n::tr("shell-phone-link-short").to_owned())
}

/// A host from before views existed answers without them.
fn decode_views(reply: &Value) -> Result<Vec<View>, String> {
    if reply.get("views").is_none() {
        return Ok(Vec::new());
    }
    decode_list(reply, "views")
}

/// Ends every one of these views. An app with unsaved work stays open, which a
/// notification says.
pub async fn stop_views(ids: Vec<String>) {
    let stopped = ids
        .into_iter()
        .map(|session_id| command(Request::SessionStop { session_id }));
    for error in iced::futures::future::join_all(stopped)
        .await
        .into_iter()
        .filter_map(Result::err)
    {
        report(error).await;
    }
}

/// Shows why something that was asked of a phone did not happen.
pub(crate) async fn report(error: String) {
    let title = crate::i18n::tr("shell-phone-link");
    let notice = crate::battery_warnings::post_notification(
        title,
        "dev.enzim.PhoneLink",
        "device",
        title.to_owned(),
        error,
        false,
    );
    if let Err(error) = notice.await {
        eprintln!("enzimos-shell: Phone Link: {error}");
    }
}

pub async fn set_running(enabled: bool) -> Result<(), String> {
    if !can_control_service() {
        return Err("Phone Link service changes require an installed enzimOS session".into());
    }
    let controls = SystemControls::from_environment();
    if enabled
        && controls
            .run(
                "systemctl",
                &["--user", "--quiet", "is-active", "enzremote-host.service"],
            )
            .await
            .is_ok()
    {
        return Err("The previous phone host is running. Save its remote work and stop it before enabling Phone Link.".into());
    }
    if !enabled {
        // Off and Restart are confirmed in Settings because both end live work.
        // Retire a legacy checkout unit too; the query also names this unit
        // because systemd fails when it matches nothing.
        let units = controls
            .run(
                "systemctl",
                &[
                    "--user",
                    "list-unit-files",
                    "enzremote-host.service",
                    "enzimos-phone-link.service",
                    "--no-legend",
                ],
            )
            .await?;
        if units
            .lines()
            .any(|line| line.split_whitespace().next() == Some("enzremote-host.service"))
        {
            tokio::time::timeout(
                Duration::from_secs(12),
                controls.run(
                    "systemctl",
                    &["--user", "disable", "--now", "enzremote-host.service"],
                ),
            )
            .await
            .map_err(|_| "The previous phone host did not stop".to_owned())??;
        }
    }
    let operation = if enabled { "enable" } else { "disable" };
    tokio::time::timeout(
        Duration::from_secs(12),
        controls.run(
            "systemctl",
            &["--user", operation, "--now", "enzimos-phone-link.service"],
        ),
    )
    .await
    .map_err(|_| "Phone Link service did not respond".to_owned())??;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn views_say_what_a_phone_sees() {
        let reply = json!({"ok": true, "views": [
            {"id": "text-1", "kind": "app", "device_id": "a", "device_name": "Phone", "app_name": "Text"},
            {"id": "desktop:a", "kind": "desktop", "device_id": "a", "device_name": "Phone"},
        ]});
        let views = decode_views(&reply).unwrap();
        assert_eq!(views[0].app_name.as_deref(), Some("Text"));
        assert_eq!(views[1].kind, ViewKind::Desktop);
        assert!(
            decode_views(&json!({"ok": true, "sessions": []}))
                .unwrap()
                .is_empty()
        );
    }
}
