use super::Secret;
use super::nm_bus::{Settings, WIFI, proxy, string};
use crate::{bus, session_activity};
use enzimos_shell::i18n::tr;
use std::{collections::HashMap, time::Duration};
use zbus::{
    Connection, Proxy,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

const MANAGER: &str = "org.freedesktop.NetworkManager";
const ROOT: &str = "/org/freedesktop/NetworkManager";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const PROFILE: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const MARKER: &str = "dev.enzim.hotspot";
const WPA2_AP: u32 = 0x40 | 0x20 | 0x08;
const NM_ACTIVATED: u32 = 2;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub supported: bool,
    pub ready: bool,
    pub active: Option<Active>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Active {
    pub ssid: String,
    pub uuid: String,
}

struct Device {
    path: OwnedObjectPath,
    state: u32,
    mode: u32,
}

pub fn valid_credentials(ssid: &str, password: &str) -> bool {
    !ssid.trim().is_empty()
        && ssid.len() <= 32
        && !ssid.chars().any(char::is_control)
        && (8..=63).contains(&password.len())
        && password.bytes().all(|byte| (b' '..=b'~').contains(&byte))
}

async fn devices(system: &Connection, manager: &Proxy<'_>) -> Option<Vec<Device>> {
    let paths: Vec<OwnedObjectPath> = manager.call("GetDevices", &()).await.ok()?;
    let mut devices = Vec::new();
    for path in paths.into_iter().take(64) {
        let Some(device) = proxy(system, path.as_str(), DEVICE).await else {
            continue;
        };
        if device.get_property::<u32>("DeviceType").await.ok() != Some(2) {
            continue;
        }
        let Some(wireless) = proxy(system, path.as_str(), WIRELESS).await else {
            continue;
        };
        if let (Ok(capabilities), Ok(state), Ok(mode)) = (
            wireless.get_property::<u32>("WirelessCapabilities").await,
            device.get_property::<u32>("State").await,
            wireless.get_property::<u32>("Mode").await,
        ) && capabilities & WPA2_AP == WPA2_AP
            && state != 10
        {
            devices.push(Device { path, state, mode });
        }
    }
    Some(devices)
}

fn available_device(devices: &[Device]) -> Option<&OwnedObjectPath> {
    devices
        .iter()
        .filter(|device| matches!(device.state, 30 | 100) && device.mode != 3)
        .min_by_key(|device| device.state)
        .map(|device| &device.path)
}

pub(super) fn is_hotspot(profile: &Settings) -> bool {
    let marker = profile
        .get("user")
        .and_then(|user| user.get("data"))
        .and_then(|data| data.try_clone().ok())
        .and_then(|data| HashMap::<String, String>::try_from(data).ok())
        .and_then(|mut data| data.remove(MARKER));
    marker.as_deref() == Some("1") && string(profile, WIFI, "mode").as_deref() == Some("ap")
}

fn owned_profile(profile: &Settings, account: &str) -> Option<Active> {
    let permissions = profile.get("connection")?.get("permissions")?;
    let permissions = Vec::<String>::try_from(permissions.try_clone().ok()?).ok()?;
    let only_owner = match permissions.as_slice() {
        [permission] => permission
            .strip_prefix("user:")
            .is_some_and(|user| user.split(':').next() == Some(account)),
        _ => false,
    };
    if !only_owner
        || !is_hotspot(profile)
        || string(profile, "ipv4", "method").as_deref() != Some("shared")
    {
        return None;
    }
    let ssid = profile.get(WIFI)?.get("ssid")?;
    Some(Active {
        ssid: String::from_utf8(Vec::<u8>::try_from(ssid.try_clone().ok()?).ok()?).ok()?,
        uuid: string(profile, "connection", "uuid")?,
    })
}

async fn owned_active(
    system: &Connection,
    manager: &Proxy<'_>,
    account: &str,
) -> Option<(OwnedObjectPath, Active)> {
    let paths: Vec<OwnedObjectPath> = manager.get_property("ActiveConnections").await.ok()?;
    for path in paths.into_iter().take(64) {
        let profile = async {
            let active = proxy(system, path.as_str(), ACTIVE).await?;
            let settings: OwnedObjectPath = active.get_property("Connection").await.ok()?;
            let profile = proxy(system, settings.as_str(), PROFILE).await?;
            let settings = profile.call("GetSettings", &()).await.ok()?;
            owned_profile(&settings, account)
        };
        if let Some(active) = profile.await {
            return Some((path, active));
        }
    }
    None
}

pub(super) async fn read(system: &Connection) -> Status {
    let Some(manager) = proxy(system, ROOT, MANAGER).await else {
        return Status::default();
    };
    let (devices, account) = tokio::join!(
        devices(system, &manager),
        session_activity::local_account(system, false)
    );
    let devices = devices.unwrap_or_default();
    let active = if let Some(account) = account {
        owned_active(system, &manager, &account)
            .await
            .map(|(_, active)| active)
    } else {
        None
    };
    Status {
        supported: !devices.is_empty(),
        ready: available_device(&devices).is_some(),
        active,
    }
}

fn profile<'a>(
    ssid: &'a str,
    password: &'a str,
    account: &str,
) -> HashMap<&'static str, HashMap<&'static str, Value<'a>>> {
    HashMap::from([
        (
            "connection",
            HashMap::from([
                ("id", Value::from(ssid)),
                ("type", Value::from(WIFI)),
                ("autoconnect", Value::from(false)),
                ("permissions", Value::from(vec![format!("user:{account}:")])),
            ]),
        ),
        (
            WIFI,
            HashMap::from([
                ("ssid", Value::from(ssid.as_bytes().to_vec())),
                ("mode", Value::from("ap")),
            ]),
        ),
        (
            "802-11-wireless-security",
            HashMap::from([
                ("key-mgmt", Value::from("wpa-psk")),
                ("proto", Value::from(vec!["rsn"])),
                ("pairwise", Value::from(vec!["ccmp"])),
                ("group", Value::from(vec!["ccmp"])),
                ("psk", Value::from(password)),
            ]),
        ),
        ("ipv4", HashMap::from([("method", Value::from("shared"))])),
        ("ipv6", HashMap::from([("method", Value::from("disabled"))])),
        (
            "user",
            HashMap::from([("data", Value::from(HashMap::from([(MARKER, "1")])))]),
        ),
    ])
}

enum Change<'a> {
    Start(&'a str, &'a Secret),
    Stop(&'a str),
}

pub(super) async fn start(ssid: &str, password: &Secret) -> Result<(), String> {
    if !valid_credentials(ssid, &password.0) {
        return Err(tr("shell-hotspot-invalid-credentials").into());
    }
    change(Change::Start(ssid, password)).await
}

pub(super) async fn stop(uuid: &str) -> Result<(), String> {
    change(Change::Stop(uuid)).await
}

async fn change(change: Change<'_>) -> Result<(), String> {
    static CHANGE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _change = CHANGE.lock().await;
    let work = async {
        let fail = || tr("shell-hotspot-change-failed").to_owned();
        let system = bus::system().await.ok_or_else(fail)?;
        let owner = || async {
            session_activity::local_account(&system, true)
                .await
                .ok_or_else(|| tr("shell-network-active-session-required").to_owned())
        };
        let account = owner().await?;
        let manager = proxy(&system, ROOT, MANAGER).await.ok_or_else(fail)?;
        let active = owned_active(&system, &manager, &account).await;
        match change {
            Change::Stop(uuid) => {
                let (path, _) = active
                    .filter(|(_, active)| active.uuid == uuid)
                    .ok_or_else(fail)?;
                if owner().await? != account {
                    return Err(fail());
                }
                manager
                    .call("DeactivateConnection", &(path,))
                    .await
                    .map_err(|_| fail())
            }
            Change::Start(ssid, password) => {
                if active.is_some()
                    || manager.get_property::<bool>("WirelessEnabled").await.ok() != Some(true)
                {
                    return Err(fail());
                }
                let devices = devices(&system, &manager).await.ok_or_else(fail)?;
                let device = available_device(&devices).ok_or_else(fail)?;
                if owner().await? != account {
                    return Err(fail());
                }
                let path = activate(&system, &manager, device, ssid, &password.0, &account)
                    .await
                    .ok_or_else(fail)?;
                if owner().await.is_ok_and(|current| current == account) {
                    Ok(())
                } else {
                    let _ = manager
                        .call::<_, _, ()>("DeactivateConnection", &(path,))
                        .await;
                    Err(tr("shell-network-active-session-required").into())
                }
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(35), work)
        .await
        .unwrap_or_else(|_| Err(tr("shell-hotspot-change-failed").into()))
}

async fn activate(
    system: &Connection,
    manager: &Proxy<'_>,
    device: &OwnedObjectPath,
    ssid: &str,
    password: &str,
    account: &str,
) -> Option<OwnedObjectPath> {
    let no_specific = ObjectPath::try_from("/").ok()?;
    if !manager
        .get_property::<bool>("NetworkingEnabled")
        .await
        .ok()?
    {
        return None;
    }
    let (_, active, _): (
        OwnedObjectPath,
        OwnedObjectPath,
        HashMap<String, OwnedValue>,
    ) = manager
        .call(
            "AddAndActivateConnection2",
            &(
                profile(ssid, password, account),
                device,
                no_specific,
                HashMap::from([("persist", Value::from("volatile"))]),
            ),
        )
        .await
        .ok()?;
    let result = tokio::time::timeout(Duration::from_secs(12), async {
        let status = proxy(system, active.as_str(), ACTIVE).await?;
        loop {
            match status.get_property::<u32>("State").await.ok()? {
                NM_ACTIVATED => return Some(()),
                0 | 1 => tokio::time::sleep(Duration::from_millis(250)).await,
                _ => return None,
            }
        }
    })
    .await;
    if matches!(result, Ok(Some(()))) {
        Some(active)
    } else {
        let _ = manager
            .call::<_, _, ()>("DeactivateConnection", &(&active,))
            .await;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    const AP_DEVICE: &str = "/org/freedesktop/NetworkManager/Devices/2";
    const CONNECTION: &str = "/org/freedesktop/NetworkManager/Settings/1";
    const ACTIVATION: &str = "/org/freedesktop/NetworkManager/ActiveConnection/1";
    const UUID: &str = "4b13d4df-a085-4995-8c03-f09f04682b11";

    type ActivationReply = (
        OwnedObjectPath,
        OwnedObjectPath,
        HashMap<String, OwnedValue>,
    );

    struct NetworkManager(Arc<Mutex<Option<Settings>>>);

    #[zbus::interface(name = "org.freedesktop.NetworkManager")]
    impl NetworkManager {
        #[zbus(property)]
        fn networking_enabled(&self) -> bool {
            true
        }

        #[zbus(property)]
        fn active_connections(&self) -> Vec<OwnedObjectPath> {
            vec![OwnedObjectPath::try_from(ACTIVATION).unwrap()]
        }

        fn add_and_activate_connection2(
            &self,
            mut connection: Settings,
            device: OwnedObjectPath,
            specific: OwnedObjectPath,
            options: HashMap<String, OwnedValue>,
        ) -> zbus::fdo::Result<ActivationReply> {
            if device.as_str() != AP_DEVICE
                || specific.as_str() != "/"
                || options
                    .get("persist")
                    .and_then(|mode| mode.downcast_ref::<&str>().ok())
                    != Some("volatile")
            {
                return Err(zbus::fdo::Error::InvalidArgs("wrong activation".into()));
            }
            let section = connection.get_mut("connection").ok_or_else(|| {
                zbus::fdo::Error::InvalidArgs("missing connection section".into())
            })?;
            section.insert(
                "uuid".into(),
                OwnedValue::from(zbus::zvariant::Str::from(UUID)),
            );
            *self
                .0
                .lock()
                .map_err(|_| zbus::fdo::Error::Failed("profile lock poisoned".into()))? =
                Some(connection);
            let path = |path| {
                OwnedObjectPath::try_from(path).map_err(|error: zbus::zvariant::Error| {
                    zbus::fdo::Error::Failed(error.to_string())
                })
            };
            Ok((path(CONNECTION)?, path(ACTIVATION)?, HashMap::new()))
        }
    }

    struct ActiveConnection;

    #[zbus::interface(name = "org.freedesktop.NetworkManager.Connection.Active")]
    impl ActiveConnection {
        #[zbus(property)]
        fn state(&self) -> u32 {
            NM_ACTIVATED
        }

        #[zbus(property)]
        fn connection(&self) -> OwnedObjectPath {
            OwnedObjectPath::try_from(CONNECTION).unwrap()
        }
    }

    struct Profile(Arc<Mutex<Option<Settings>>>);

    #[zbus::interface(name = "org.freedesktop.NetworkManager.Settings.Connection")]
    impl Profile {
        fn get_settings(&self) -> Settings {
            let mut result = self.0.lock().unwrap().clone().unwrap();
            result
                .get_mut("802-11-wireless-security")
                .unwrap()
                .remove("psk");
            result
        }
    }

    #[tokio::test]
    async fn hotspot_activation_is_volatile_protected_and_owned_by_one_account() {
        let bus = crate::test_bus::Bus::start();
        let profiles = Arc::new(Mutex::new(None));
        let service = bus
            .serve(MANAGER, ROOT, NetworkManager(Arc::clone(&profiles)))
            .await;
        service
            .object_server()
            .at(ACTIVATION, ActiveConnection)
            .await
            .unwrap();
        service
            .object_server()
            .at(CONNECTION, Profile(Arc::clone(&profiles)))
            .await
            .unwrap();
        let client = bus.client().await;
        let manager = proxy(&client, ROOT, MANAGER).await.unwrap();
        let path = OwnedObjectPath::try_from(AP_DEVICE).unwrap();
        let devices = [
            Device {
                path: OwnedObjectPath::try_from("/ap").unwrap(),
                state: 100,
                mode: 3,
            },
            Device {
                path: OwnedObjectPath::try_from("/station").unwrap(),
                state: 100,
                mode: 2,
            },
            Device {
                path: path.clone(),
                state: 30,
                mode: 0,
            },
        ];
        assert_eq!(available_device(&devices), Some(&path));
        assert_eq!(
            activate(&client, &manager, &path, "Lab", "fixture password", "alice")
                .await
                .unwrap()
                .as_str(),
            ACTIVATION
        );
        assert!(owned_active(&client, &manager, "bob").await.is_none());
        let (_, active) = owned_active(&client, &manager, "alice").await.unwrap();
        assert_eq!(
            active,
            Active {
                ssid: "Lab".into(),
                uuid: UUID.into()
            }
        );
        let profile = profiles.lock().unwrap();
        let profile = profile.as_ref().unwrap();
        let security = "802-11-wireless-security";
        assert_eq!(
            string(profile, security, "key-mgmt").as_deref(),
            Some("wpa-psk")
        );
        assert_eq!(
            string(profile, security, "psk").as_deref(),
            Some("fixture password")
        );
        let proto = profile[security]["proto"].try_clone().unwrap();
        assert_eq!(Vec::<String>::try_from(proto).unwrap(), ["rsn"]);
        assert!(
            !profile["connection"]["autoconnect"]
                .downcast_ref::<bool>()
                .unwrap()
        );
        assert!(!valid_credentials(&"é".repeat(17), "fixture password"));
        assert!(!valid_credentials("Lab", "short"));
        assert!(valid_credentials("Lab", "fixture password"));
    }
}
