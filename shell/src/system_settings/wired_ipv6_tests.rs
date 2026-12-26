//! Wired 802.1X, IPv6 and Bluetooth audio requests against fake `nmcli`,
//! `pw-dump` and `wpctl` tools.

use super::*;
use std::path::Path;

fn settings(root: &Path) -> SystemSettings {
    SystemSettings {
        controls: SystemControls::fixture(root),
        demo: false,
        writes_allowed: true,
        enzimos: std::sync::Arc::new(super::BackendCell::absent()),
    }
}

fn script(root: &Path, name: &str, body: &str) {
    let path = root.join(name);
    crate::test_files::write_executable(&path, format!("#!/bin/sh\n{body}\n"), 0o700);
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

