use super::{Dialogs, Options, PortalDialog, PortalDialogAnswer, PortalDialogKind};
use crate::desktop_portal::owned;
use zbus::zvariant::{ObjectPath, Value};

const MAX_DEVICES: usize = 32;

/// One device an app asked to open, as the user sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsbDevice {
    pub id: String,
    pub name: String,
    pub writable: bool,
}

pub(super) struct Usb(Dialogs);

impl Usb {
    pub(super) fn new(dialogs: Dialogs) -> Self {
        Self(dialogs)
    }
}

fn string(options: &Options, key: &str) -> Option<String> {
    options
        .get(key)
        .and_then(|value| <&str>::try_from(value).ok())
        .map(|text| {
            text.chars()
                .filter(|c| !c.is_control())
                .take(160)
                .collect::<String>()
        })
        .filter(|text| !text.trim().is_empty())
}

fn properties(info: &Options) -> Options {
    info.get("properties")
        .and_then(|value| value.try_clone().ok())
        .and_then(|value| Options::try_from(value).ok())
        .unwrap_or_default()
}

/// A readable name from udev's hardware database, else the vendor and
/// product IDs.
fn device_name(info: &Options) -> String {
    let properties = properties(info);
    let field = |keys: &[&str]| keys.iter().find_map(|key| string(&properties, key));
    let vendor = field(&["ID_VENDOR_FROM_DATABASE", "ID_VENDOR"]);
    let model = field(&["ID_MODEL_FROM_DATABASE", "ID_MODEL"]);
    match (vendor, model) {
        (Some(vendor), Some(model)) if model.starts_with(&vendor) => model,
        (Some(vendor), Some(model)) => format!("{vendor} {model}"),
        (None, Some(model)) => model,
        (vendor, None) => {
            let ids = field(&["ID_VENDOR_ID"]).zip(field(&["ID_MODEL_ID"]));
            match (vendor, ids) {
                (Some(vendor), _) => vendor,
                (None, Some((vendor, product))) => format!("{vendor}:{product}"),
                (None, None) => crate::i18n::tr("shell-portal-usb-unknown-device").to_owned(),
            }
        }
    }
}

fn devices(requested: &[(String, Options, Options)]) -> Option<Vec<UsbDevice>> {
    if requested.is_empty() || requested.len() > MAX_DEVICES {
        return None;
    }
    requested
        .iter()
        .map(|(id, info, access)| {
            (!id.is_empty() && id.len() <= 512 && !id.chars().any(char::is_control)).then(|| {
                UsbDevice {
                    id: id.clone(),
                    name: device_name(info),
                    writable: access
                        .get("writable")
                        .and_then(|value| bool::try_from(value).ok())
                        .unwrap_or(false),
                }
            })
        })
        .collect()
}

/// The chosen subset, each with the access options the app asked for.
fn granted(
    requested: Vec<(String, Options, Options)>,
    chosen: &[String],
) -> Vec<(String, Options)> {
    requested
        .into_iter()
        .filter(|(id, _, _)| chosen.contains(id))
        .map(|(id, _, access)| (id, access))
        .collect()
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Usb")]
impl Usb {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "the portal method signature is fixed by the D-Bus interface"
    )]
    async fn acquire_devices(
        &self,
        #[zbus(object_server)] server: &zbus::ObjectServer,
        #[zbus(header)] header: zbus::message::Header<'_>,
        handle: ObjectPath<'_>,
        window: &str,
        app_id: &str,
        requested: Vec<(String, Options, Options)>,
        options: Options,
    ) -> (u32, Options) {
        let Some(shown) = devices(&requested) else {
            return (2, Options::new());
        };
        let prepare = async {
            Ok(PortalDialog::new(
                app_id,
                window,
                &options,
                PortalDialogKind::UseDevices { devices: shown },
            ))
        };
        let chosen = match self.0.ask(server, handle, header, None, prepare).await {
            Ok(PortalDialogAnswer::Devices(chosen)) => chosen,
            Ok(_) => return (1, Options::new()),
            Err(response) => return (response, Options::new()),
        };
        let devices = granted(requested, &chosen);
        if devices.is_empty() {
            return (1, Options::new());
        }
        (
            0,
            Options::from([("devices".into(), owned(Value::from(devices)))]),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(pairs: &[(&str, &str)]) -> Options {
        let properties: Options = pairs
            .iter()
            .map(|(key, value)| ((*key).into(), owned(Value::from(*value))))
            .collect();
        Options::from([("properties".into(), owned(Value::from(properties)))])
    }

    #[test]
    fn names_come_from_the_hardware_database_then_ids() {
        assert_eq!(
            device_name(&info(&[
                ("ID_VENDOR_FROM_DATABASE", "Yubico.com"),
                ("ID_MODEL_FROM_DATABASE", "Yubikey 4/5 OTP+U2F+CCID"),
            ])),
            "Yubico.com Yubikey 4/5 OTP+U2F+CCID"
        );
        assert_eq!(
            device_name(&info(&[
                ("ID_VENDOR", "Arduino"),
                ("ID_MODEL", "Arduino Uno"),
            ])),
            "Arduino Uno"
        );
        assert_eq!(
            device_name(&info(&[("ID_VENDOR_ID", "1d50"), ("ID_MODEL_ID", "6089")])),
            "1d50:6089"
        );
        assert_eq!(
            device_name(&info(&[("ID_MODEL", "Bad\u{7}Name")])),
            "BadName"
        );
    }

    #[test]
    fn only_chosen_devices_are_granted_with_their_requested_access() {
        let writable = Options::from([("writable".into(), owned(Value::from(true)))]);
        let requested = vec![
            ("a".to_owned(), Options::new(), writable.clone()),
            ("b".to_owned(), Options::new(), Options::new()),
        ];
        let shown = devices(&requested).expect("valid request");
        assert!(shown[0].writable && !shown[1].writable);
        let result = granted(requested, &["b".into(), "unknown".into()]);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].0, "b");
        assert!(devices(&[]).is_none());
        assert!(devices(&[("".into(), Options::new(), Options::new())]).is_none());
    }
}
