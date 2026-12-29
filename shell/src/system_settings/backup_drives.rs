//! USB drives that Files' mount service can erase, to prepare one for backups.

use super::files_shares::mount_proxy;
use crate::i18n::tr;
use serde_json::Value;
use std::time::Duration;

/// The service's answer while files on the drive are open. It names the programs.
const IN_USE: &str = "dev.enzim.Mount1.Error.Busy";

/// The service's answer when it erased the drive but couldn't prepare it.
const UNFINISHED: &str = "dev.enzim.Mount1.Error.Unfinished";

/// Why a drive wasn't prepared.
#[derive(Clone, Debug)]
pub struct Failure {
    /// The drive was erased already.
    pub erased: bool,
    pub message: String,
}

/// A USB drive with ordinary volumes, or with nothing on it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsbDrive {
    /// The mount service's id of the drive's volume.
    id: String,
    /// The service's identity of this exact drive and everything on it, which
    /// it checks again before it erases anything.
    target: Option<String>,
    /// Explanation for a drive that cannot be erased.
    pub blocked: Option<&'static str>,
    /// The kernel's sequence number of this connection.
    sequence: u64,
    /// The device numbers, `major:minor`, of the disk and its partitions.
    devices: Vec<String>,
    /// The drive's maker, model and serial number, as far as it reports them.
    pub name: String,
    /// The size of the whole drive.
    pub bytes: Option<u64>,
    /// The name of the volume; none for a drive without one.
    pub volume: Option<String>,
}

/// The drive name shown in the picker and confirmation.
pub fn usb_name(drive: &UsbDrive) -> &str {
    if drive.name.is_empty() {
        tr("shell-unnamed-drive")
    } else {
        &drive.name
    }
}
/// The formatted size shown in the picker and confirmation.
pub fn usb_size(drive: &UsbDrive) -> String {
    drive.bytes.map_or_else(
        || tr("shell-size-unknown").into(),
        enzui_widgets::file_browser::format_bytes,
    )
}
impl UsbDrive {
    /// Compare the actual text in the picker, including rounded sizes.
    pub fn ambiguous(&self, drives: &[Self]) -> bool {
        drives.iter().any(|other| {
            self.sequence != other.sequence
                && usb_name(self) == usb_name(other)
                && self.volume == other.volume
                && usb_size(self) == usb_size(other)
        })
    }

    /// Whether the service allows the drive to be erased for backups.
    pub fn erasable(&self) -> bool {
        self.target.is_some()
    }
    /// Whether `device` was on this drive while `connected`, which lists
    /// `major:minor sequence`, was true.
    pub fn holds(&self, device: &str, connected: &[String]) -> bool {
        self.devices.iter().any(|number| number == device)
            && connected.contains(&format!("{device} {}", self.sequence))
    }
    /// Whether this is still the same drive, connected without a break.
    pub fn same(&self, other: &Self) -> bool {
        self == other
    }
}

fn disk_path(device: &str) -> Option<std::path::PathBuf> {
    let path = std::fs::canonicalize(device).ok()?;
    let class = std::path::Path::new("/sys/class/block").join(path.file_name()?);
    let own = std::fs::canonicalize(&class).ok()?;
    let disk = if class.join("partition").exists() {
        own.parent()?.to_owned()
    } else {
        own
    };
    Some(disk)
}

pub(super) fn destination_name(uuid: &str) -> Option<String> {
    if uuid.is_empty() || !uuid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return None;
    }
    let disk = disk_path(&format!("/dev/disk/by-uuid/{uuid}"))?;
    let size = disk_bytes(&disk).filter(|size| *size > 0)?;
    let kind = if disk
        .ancestors()
        .any(|dir| dir.join("idVendor").exists() && dir.join("bDeviceClass").exists())
    {
        tr("shell-disks-usb-drive")
    } else {
        tr("shell-drive")
    };
    Some(format!(
        "{kind} ({})",
        enzui_widgets::file_browser::format_bytes(size)
    ))
}

fn disk_bytes(disk: &std::path::Path) -> Option<u64> {
    std::fs::read_to_string(disk.join("size"))
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()?
        .checked_mul(512)
}

fn hardware(device: &str) -> Option<(Vec<String>, Option<u64>)> {
    let disk = disk_path(device)?;
    let number = |folder: &std::path::Path| {
        let number = std::fs::read_to_string(folder.join("dev")).ok()?;
        Some(number.trim().to_owned())
    };
    let mut devices = vec![number(&disk)?];
    for entry in std::fs::read_dir(&disk).ok()?.flatten() {
        if entry.path().join("partition").exists() {
            devices.extend(number(&entry.path()));
        }
    }
    Some((devices, disk_bytes(&disk)))
}

/// The USB drives with ordinary volumes or without any in a `List` snapshot.
fn from_snapshot(
    snapshot: &Value,
    hardware: impl Fn(&str) -> Option<(Vec<String>, Option<u64>)>,
) -> Vec<UsbDrive> {
    let shown = |text: &str| -> String {
        let plain = text.chars().filter(|c| !c.is_control());
        plain.take(160).collect::<String>().trim().to_owned()
    };
    let read = |item: &Value| {
        let text = |key: &str| item[key].as_str();
        let target = text("prepare_target").map(str::to_owned);
        let sequence = item["disk_sequence"].as_u64()?;
        let (devices, bytes) = text("device").and_then(&hardware)?;
        let blocked = if item["read_only"] == true {
            Some("shell-this-drive-is-read-only")
        } else if bytes.is_some_and(|size| size < 120_000_000) {
            Some("shell-backup-drive-too-small")
        } else if item["several_volumes"] == true {
            Some("shell-drive-has-several-volumes")
        } else if target.is_none()
            && (item["prepare_in_use"] == true || item["mount_path"].is_string())
        {
            Some("shell-backup-drive-in-use")
        } else if target.is_some() {
            None
        } else {
            return None;
        };
        Some(UsbDrive {
            id: text("id")?.to_owned(),
            target: target.filter(|_| blocked.is_none()),
            blocked,
            sequence,
            devices,
            // The detail starts with the size of the volume alone.
            name: text("detail")
                .and_then(|detail| detail.split_once(" · "))
                .map(|(_, name)| shown(name))
                .unwrap_or_default(),
            bytes,
            volume: text("label").filter(|label| !label.is_empty()).map(shown),
        })
    };
    ["items", "empty"]
        .iter()
        .filter_map(|list| snapshot[*list].as_array())
        .flatten()
        .filter_map(read)
        .collect()
}

/// The USB drives with ordinary volumes or without any; empty when the mount service is absent.
pub async fn connected() -> Vec<UsbDrive> {
    let Some(proxy) = mount_proxy().await else {
        return Vec::new();
    };
    let snapshot: Option<String> =
        tokio::time::timeout(Duration::from_secs(10), proxy.call("BackupDrives", &()))
            .await
            .ok()
            .and_then(Result::ok);
    snapshot
        .and_then(|text| serde_json::from_str(&text).ok())
        .map(|value| from_snapshot(&value, hardware))
        .unwrap_or_default()
}

/// Erases the whole drive and gives it one empty volume for backups. Returns
/// the verified UUID of the new file system.
///
/// The service refuses a drive that was unplugged or changed in between,
/// belongs to the system or has open files.
pub async fn erase(drive: UsbDrive) -> Result<String, Failure> {
    let failure = |message: &str| Failure {
        erased: false,
        message: message.to_owned(),
    };
    let failed = || failure(crate::i18n::tr("shell-erase-drive-failed"));
    // A second stick can arrive before the list refreshes in Settings.
    let current = connected().await;
    if drive.ambiguous(&current) {
        return Err(failure(tr("shell-backup-drives-look-alike")));
    }
    if !current.contains(&drive) {
        return Err(failed());
    }
    let target = drive.target.as_deref().ok_or_else(failed)?;
    let proxy = mount_proxy()
        .await
        .ok_or_else(|| failure(crate::i18n::tr("shell-files-share-unavailable")))?;
    proxy
        .call("PrepareForBackups", &(drive.id.as_str(), target))
        .await
        .map_err(|error| match error {
            zbus::Error::MethodError(name, Some(message), _)
                if [IN_USE, UNFINISHED].contains(&name.as_str()) && !message.trim().is_empty() =>
            {
                Failure {
                    erased: name.as_str() == UNFINISHED,
                    message,
                }
            }
            _ => failed(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_visible_differences_distinguish_two_sticks() {
        let first = UsbDrive {
            name: "USB".into(),
            volume: Some("Photos".into()),
            bytes: Some(8_000_000_000),
            sequence: 1,
            ..UsbDrive::default()
        };
        let mut second = UsbDrive {
            sequence: 2,
            bytes: Some(8_000_000_001),
            ..first.clone()
        };
        assert!(first.ambiguous(std::slice::from_ref(&second)));
        second.name.push_str(" ABC");
        assert!(!first.ambiguous(std::slice::from_ref(&second)));
        second.name.clone_from(&first.name);
        second.volume = Some("Music".into());
        assert!(!first.ambiguous(&[second]));
    }

    #[test]
    fn only_drives_the_service_allows_are_erasable_and_only_while_connected() {
        let item = |id: &str, target: Option<&str>, several: bool| {
            json!({"id": id, "label": "PHOTOS", "device": id, "disk_sequence": 7,
                "detail": "8 GB · ACME Stick · 1234", "can_format": true,
                "prepare_target": target, "several_volumes": several})
        };
        let mut snapshot = json!({
            "items": [item("a", Some("t"), false), item("b", None, true), item("c", None, false)],
            "empty": [item("d", Some("u"), false)],
        });
        snapshot["items"][0]["mount_path"] = json!("/run/media/user/PHOTOS");
        snapshot["items"][2]["prepare_in_use"] = json!(true);
        let found = from_snapshot(&snapshot, |device| {
            Some((vec![device.into()], Some(8 << 30)))
        });
        let erasable: Vec<_> = found
            .iter()
            .map(|d| (d.id.as_str(), d.erasable()))
            .collect();
        assert_eq!(
            erasable,
            [("a", true), ("b", false), ("c", false), ("d", true)]
        );
        assert_eq!(found[0].name, "ACME Stick · 1234");
        assert_eq!(found[0].volume.as_deref(), Some("PHOTOS"));
        assert!(found[0].holds("a", &["a 7".into()]));
        assert!(
            !found[0].holds("a", &["a 8".into()]),
            "another drive took its place"
        );
    }
}
