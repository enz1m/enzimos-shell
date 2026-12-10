//! Wired 802.1X, IPv6 and Bluetooth audio requests against fake `nmcli`,
//! `pw-dump` and `wpctl` tools.

use super::*;
use std::path::Path;

fn settings(root: &Path) -> SystemSettings {
    SystemSettings {
        controls: SystemControls::fixture(root),
        demo: false,
        writes_allowed: true,
        enzimos: std::sync::Arc::new(tokio::sync::OnceCell::new_with(Some(None))),
    }
}

fn script(root: &Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let path = root.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

/// eth0 is connected through a PEAP profile, eth1 is plugged in without
/// one. `fail` makes activation report missing secrets.
fn fake_nmcli(root: &Path) {
    let (log, secrets, fail) = (
        root.join("log").display().to_string(),
        root.join("secrets").display().to_string(),
        root.join("fail").display().to_string(),
    );
    script(
        root,
        "nmcli",
        &format!(
            r#"case "$*" in
"-t -f NETWORKING general") echo enabled;;
"-t -f WIFI radio") echo disabled;;
"-t -f DEVICE,TYPE,STATE,CONNECTION device status")
  echo 'eth0:ethernet:connected:Office LAN'
  echo 'eth1:ethernet:disconnected:';;
"-t -f NAME,UUID,TYPE,ACTIVE connection show") echo 'Office LAN:uuid-office:802-3-ethernet:yes';;
*"device show eth0") printf 'GENERAL.CON-UUID:uuid-office\nIP4.ADDRESS[1]:10.0.0.5/24\n';;
"-t -f connection.type,802-1x.eap connection show uuid uuid-office")
  printf 'connection.type:802-3-ethernet\n802-1x.eap:peap\n';;
"-t -f connection.type,802-1x.eap connection show uuid uuid-wifi")
  printf 'connection.type:802-11-wireless\n';;
*"passwd-file /dev/stdin")
  echo "$*" >> '{log}'
  cat >> '{secrets}'
  if [ -e '{fail}' ]; then
    echo 'Error: Connection activation failed: Secrets were required, but not provided.' >&2
    exit 4
  fi;;
*) echo "$*" >> '{log}';;
esac"#
        ),
    );
}

fn log(root: &Path) -> String {
    std::fs::read_to_string(root.join("log")).unwrap_or_default()
}

fn peap() -> Wired8021x {
    Wired8021x {
        identity: "alice".into(),
        server: ServerCheck::Domain("radius.example.org".into()),
        ..Wired8021x::default()
    }
}

#[tokio::test]
async fn wired_8021x_changes_the_links_profile_with_the_password_on_stdin() {
    let root = tempfile::tempdir().unwrap();
    fake_nmcli(root.path());
    let settings = settings(root.path());
    let network = settings.network().await;
    let office = network.interfaces.iter().find(|i| i.device == "eth0").unwrap();
    assert_eq!(office.connection_uuid, "uuid-office");

    settings
        .apply(&Request::Wired8021x {
            device: "eth0".into(),
            connection: "uuid-office".into(),
            security: Some(Wired8021x { eap: Eap::Ttls, inner: InnerAuth::Pap, ..peap() }),
            secret: Some(Secret("hunter2 pass".into())),
        })
        .await
        .unwrap();
    let log = log(root.path());
    assert!(
        log.contains("connection modify uuid uuid-office 802-1x.eap ttls 802-1x.identity alice"),
        "{log}"
    );
    assert!(log.contains("802-1x.phase2-auth pap"), "{log}");
    assert!(log.contains("802-1x.domain-suffix-match radius.example.org"), "{log}");
    assert!(
        log.contains("--wait 45 connection up uuid uuid-office ifname eth0 passwd-file /dev/stdin"),
        "{log}"
    );
    assert!(!log.contains("hunter2"), "the password never reaches a command line: {log}");
    assert_eq!(
        std::fs::read_to_string(root.path().join("secrets")).unwrap(),
        "802-1x.identity:alice\n802-1x.password:hunter2 pass\n"
    );
}

#[tokio::test]
async fn a_saved_password_for_the_same_method_is_kept() {
    let root = tempfile::tempdir().unwrap();
    fake_nmcli(root.path());
    let settings = settings(root.path());
    // PEAP is stored, so leaving the password empty keeps it.
    settings
        .apply(&Request::Wired8021x {
            device: "eth0".into(),
            connection: "uuid-office".into(),
            security: Some(peap()),
            secret: None,
        })
        .await
        .unwrap();
    let log = log(root.path());
    assert!(log.contains("--wait 45 connection up uuid uuid-office ifname eth0\n"), "{log}");
    assert!(!root.path().join("secrets").exists());
    // Switching method needs the new secret.
    let error = settings
        .apply(&Request::Wired8021x {
            device: "eth0".into(),
            connection: "uuid-office".into(),
            security: Some(Wired8021x { eap: Eap::Ttls, ..peap() }),
            secret: None,
        })
        .await
        .unwrap_err();
    assert_eq!(error, tr("shell-enter-your-password"));
}

#[tokio::test]
async fn a_link_without_a_profile_gets_one_that_is_removed_when_sign_in_fails() {
    let root = tempfile::tempdir().unwrap();
    fake_nmcli(root.path());
    std::fs::write(root.path().join("fail"), "").unwrap();
    let settings = settings(root.path());
    let error = settings
        .apply(&Request::Wired8021x {
            device: "eth1".into(),
            connection: String::new(),
            security: Some(peap()),
            secret: Some(Secret("wrong".into())),
        })
        .await
        .unwrap_err();
    assert_eq!(
        error,
        tr("shell-the-username-or-password-is-incorrect-or-the-network-did-not-answer")
    );
    let log = log(root.path());
    let added = log
        .lines()
        .find(|l| l.starts_with("connection add type ethernet ifname eth1 con-name eth1 802.1X connection.uuid "))
        .unwrap_or_else(|| panic!("{log}"));
    let uuid = added.split(" ").nth(10).unwrap();
    assert_eq!(uuid.len(), 36, "{added}");
    assert!(log.contains(&format!("connection delete uuid {uuid}")), "{log}");
}

#[tokio::test]
async fn only_a_wired_profile_on_a_present_link_is_changed() {
    let root = tempfile::tempdir().unwrap();
    fake_nmcli(root.path());
    let settings = settings(root.path());
    for (device, connection) in [("eth0", "uuid-wifi"), ("eth9", "uuid-office")] {
        assert!(
            settings
                .apply(&Request::Wired8021x {
                    device: device.into(),
                    connection: connection.into(),
                    security: Some(peap()),
                    secret: Some(Secret("pw".into())),
                })
                .await
                .is_err(),
            "{device} {connection}"
        );
    }
    assert!(!log(root.path()).contains("modify"), "{}", log(root.path()));
    // Turning 802.1X off removes the section and reconnects.
    settings
        .apply(&Request::Wired8021x {
            device: "eth0".into(),
            connection: "uuid-office".into(),
            security: None,
            secret: None,
        })
        .await
        .unwrap();
    let log = log(root.path());
    assert!(log.contains("connection modify uuid uuid-office remove 802-1x"), "{log}");
    assert!(log.contains("--wait 20 connection up uuid uuid-office ifname eth0"), "{log}");
}

#[tokio::test]
async fn ipv6_is_stored_by_profile_uuid_and_refused_when_invalid() {
    let root = tempfile::tempdir().unwrap();
    fake_nmcli(root.path());
    let settings = settings(root.path());
    let manual = Ipv6 {
        method: Ipv6Method::Manual,
        addresses: vec!["2001:DB8::0020/64".into()],
        gateway: "fe80::1".into(),
        dns: vec!["2001:db8::53".into()],
    };
    settings
        .apply(&Request::Ipv6 { connection: "Office LAN".into(), config: manual.clone() })
        .await
        .unwrap();
    let bad = Ipv6 { addresses: vec!["2001:db8::20/200".into()], ..manual };
    assert!(
        settings
            .apply(&Request::Ipv6 { connection: "Office LAN".into(), config: bad })
            .await
            .is_err()
    );
    settings
        .apply(&Request::Ipv6 {
            connection: "Office LAN".into(),
            config: Ipv6 { method: Ipv6Method::Disabled, ..Ipv6::default() },
        })
        .await
        .unwrap();
    let log = log(root.path());
    let modifies: Vec<&str> = log.lines().filter(|l| l.starts_with("connection modify")).collect();
    assert_eq!(
        modifies,
        [
            "connection modify uuid uuid-office ipv6.method manual ipv6.addresses 2001:db8::20/64 ipv6.gateway fe80::1 ipv6.dns 2001:db8::53",
            "connection modify uuid uuid-office ipv6.method disabled ipv6.addresses  ipv6.gateway ",
        ],
        "{log}"
    );
    assert_eq!(log.matches("--wait 20 connection up uuid uuid-office").count(), 2, "{log}");
}

#[tokio::test]
async fn a_bluetooth_profile_is_set_on_the_device_with_that_address() {
    let root = tempfile::tempdir().unwrap();
    let dump = root.path().join("dump.json");
    std::fs::write(&dump, crate::bluetooth_audio::tests::HEADSET).unwrap();
    let log = root.path().join("log");
    script(root.path(), "pw-dump", &format!("cat '{}'", dump.display()));
    script(
        root.path(),
        "wpctl",
        &format!(
            r#"case "$*" in
"inspect 75") printf 'id 75, type PipeWire:Interface:Device\n  * api.bluez5.address = "AC:80:0A:11:22:33"\n';;
*) echo "$*" >> '{}';;
esac"#,
            log.display()
        ),
    );
    let settings = settings(root.path());
    use crate::bluetooth_audio::Profile;
    settings
        .apply(&Request::BluetoothAudioProfile {
            address: "AC:80:0A:11:22:33".into(),
            profile: Profile::HighQuality,
        })
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "set-profile 75 1\n");
    // A device no longer listed is refused rather than another one changed.
    assert_eq!(
        settings
            .apply(&Request::BluetoothAudioProfile {
                address: "C8:7B:23:10:20:30".into(),
                profile: Profile::Headset,
            })
            .await
            .unwrap_err(),
        tr("shell-bluetooth-audio-device-gone")
    );
    // Profile changes are audio: allowed where host changes are not.
    let gated = SystemSettings { writes_allowed: false, ..settings };
    assert!(gated.allows(&Request::BluetoothAudioProfile {
        address: "AC:80:0A:11:22:33".into(),
        profile: Profile::Headset,
    }));
    assert!(!gated.allows(&Request::Ipv6 { connection: "x".into(), config: Ipv6::default() }));
}
