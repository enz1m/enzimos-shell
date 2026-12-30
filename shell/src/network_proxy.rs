//! Per-account proxy settings shared by native GIO and the portal resolver.

use crate::system_controls::SystemControls;
use enzimos_shell::i18n::tr;
use std::{collections::HashMap, net::IpAddr, time::Duration};

const PATH: &str = "/system/proxy/";
const DEFAULT_BYPASS: &str = "localhost, 127.0.0.0/8, ::1";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Off,
    Manual,
    Automatic,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Configuration {
    pub mode: Mode,
    pub host: String,
    pub port: String,
    pub bypass: String,
    pub pac: String,
}

impl Default for Configuration {
    fn default() -> Self {
        Self {
            mode: Mode::Off,
            host: String::new(),
            port: "8080".into(),
            bypass: DEFAULT_BYPASS.into(),
            pac: String::new(),
        }
    }
}

fn host(value: &str) -> Option<String> {
    let raw = value
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(value);
    if let Ok(ip) = raw.parse::<IpAddr>() {
        return Some(match ip {
            IpAddr::V4(ip) => ip.to_string(),
            IpAddr::V6(ip) => format!("[{ip}]"),
        });
    }
    (!value.is_empty()
        && value.len() <= 253
        && value.trim_end_matches('.').split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        }))
    .then(|| value.to_owned())
}

fn authority(value: &str) -> bool {
    if host(value).is_some() {
        return true;
    }
    value.rsplit_once(':').is_some_and(|(name, port)| {
        (!name.contains(':') || name.starts_with('[') && name.ends_with(']'))
            && host(name).is_some()
            && port.parse::<u16>().is_ok_and(|port| port != 0)
    })
}

fn bypass(value: &str) -> Option<Vec<&str>> {
    let names: Vec<_> = value
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect();
    (value.len() <= 2048
        && names.iter().all(|name| {
            *name == "*"
                || host(name.trim_start_matches("*.").trim_start_matches('.')).is_some()
                || name.split_once('/').is_some_and(|(address, prefix)| {
                    address
                        .parse::<IpAddr>()
                        .ok()
                        .zip(prefix.parse::<u8>().ok())
                        .is_some_and(|(ip, prefix)| prefix <= if ip.is_ipv4() { 32 } else { 128 })
                })
        }))
    .then_some(names)
}

fn pac(value: &str) -> bool {
    crate::network_connectivity::valid_uri(value)
        && !value.contains(['\'', '"', '\\', '#'])
        && value.split_once("://").is_some_and(|(_, url)| {
            let server = url.split(['/', '?']).next().unwrap_or_default();
            (!server.contains(':') || server.starts_with('[') || server.matches(':').count() == 1)
                && authority(server)
        })
}

impl Configuration {
    pub fn valid(&self) -> bool {
        match self.mode {
            Mode::Off => true,
            Mode::Manual => self.valid_host() && self.valid_port() && self.valid_bypass(),
            Mode::Automatic => self.valid_pac() && self.valid_bypass(),
        }
    }

    pub fn valid_host(&self) -> bool {
        host(self.host.trim()).is_some()
    }

    pub fn valid_port(&self) -> bool {
        self.port.trim().parse::<u16>().is_ok_and(|port| port != 0)
    }

    pub fn valid_bypass(&self) -> bool {
        bypass(&self.bypass).is_some()
    }

    pub fn valid_pac(&self) -> bool {
        pac(self.pac.trim())
    }

    fn payload(&self) -> Option<String> {
        if !self.valid() {
            return None;
        }
        if self.mode == Mode::Off {
            return Some("[/]\nmode='none'\n".into());
        }
        let bypass = bypass(&self.bypass)?
            .into_iter()
            .map(|name| format!("'{name}'"))
            .collect::<Vec<_>>()
            .join(", ");
        Some(match self.mode {
            Mode::Manual => {
                let host = host(self.host.trim())?;
                let port = self.port.trim().parse::<u16>().ok()?;
                format!(
                    "[/]\nmode='manual'\nignore-hosts=@as [{bypass}]\nuse-same-proxy=false\n\n[http]\nhost='{host}'\nport={port}\nuse-authentication=false\n\n[https]\nhost='{host}'\nport={port}\n"
                )
            }
            Mode::Automatic => format!(
                "[/]\nmode='auto'\nautoconfig-url='{}'\nignore-hosts=@as [{bypass}]\n",
                self.pac.trim()
            ),
            Mode::Off => return None,
        })
    }

    fn environment(&self) -> HashMap<String, String> {
        let mut values = HashMap::new();
        let proxy = if self.mode == Mode::Manual && self.valid() {
            host(self.host.trim())
                .map(|host| format!("http://{host}:{}", self.port.trim()))
                .unwrap_or_default()
        } else {
            String::new()
        };
        let no_proxy = match self.mode {
            Mode::Off => "*".into(),
            Mode::Manual if !proxy.is_empty() => bypass(&self.bypass).unwrap_or_default().join(","),
            _ => String::new(),
        };
        for name in [
            "http_proxy",
            "HTTP_PROXY",
            "https_proxy",
            "HTTPS_PROXY",
            "all_proxy",
            "ALL_PROXY",
            "ftp_proxy",
            "FTP_PROXY",
            "no_proxy",
            "NO_PROXY",
        ] {
            let value = match name.to_ascii_lowercase().as_str() {
                "http_proxy" | "https_proxy" => &proxy,
                "no_proxy" => &no_proxy,
                _ => "",
            };
            values.insert(name.into(), value.into());
        }
        values.insert("GIO_USE_PROXY_RESOLVER".into(), "portal".into());
        values.insert("GIO_USE_PORTALS".into(), "1".into());
        values
    }
}

fn parse(output: &str) -> (Configuration, bool) {
    let mut config = Configuration::default();
    let mut section = "";
    let mut configured = false;
    for line in output.lines() {
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = name;
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let text = |value: &str| {
            value
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
                .unwrap_or_default()
                .to_owned()
        };
        match (section, key, value) {
            ("/", "mode", "'none'" | "'manual'" | "'auto'") => {
                configured = true;
                config.mode = match value {
                    "'manual'" => Mode::Manual,
                    "'auto'" => Mode::Automatic,
                    _ => Mode::Off,
                };
            }
            ("/", "autoconfig-url", _) => config.pac = text(value),
            ("/", "ignore-hosts", "@as []") => config.bypass.clear(),
            ("/", "ignore-hosts", _) => {
                config.bypass = value
                    .trim_start_matches("@as ")
                    .trim_matches(['[', ']'])
                    .split(',')
                    .map(|value| text(value.trim()))
                    .collect::<Vec<_>>()
                    .join(", ");
            }
            ("http", "host", _) => config.host = text(value),
            ("http", "port", _) => value.clone_into(&mut config.port),
            _ => {}
        }
    }
    (config, configured)
}

async fn load(controls: &SystemControls) -> Option<(Configuration, bool)> {
    let (mode, contents) = tokio::join!(
        controls.run("gsettings", &["get", "org.gnome.system.proxy", "mode"]),
        controls.run("dconf", &["dump", PATH]),
    );
    let (mut config, explicit) = parse(&contents.ok()?);
    config.mode = match mode.ok()?.trim() {
        "'manual'" => Mode::Manual,
        "'auto'" => Mode::Automatic,
        "'none'" => Mode::Off,
        _ => return None,
    };
    let configured = explicit || config.mode != Mode::Off;
    Some((config, configured))
}

pub(crate) async fn read(controls: &SystemControls) -> Option<Configuration> {
    load(controls).await.map(|(config, _)| config)
}

/// Environment for newly activated desktop applications.
pub async fn session_environment() -> HashMap<String, String> {
    if crate::desktop_session::mode() != crate::desktop_session::Mode::Installed {
        return HashMap::new();
    }
    load(&SystemControls::from_environment())
        .await
        .filter(|(_, configured)| *configured)
        .map(|(config, _)| config.environment())
        .unwrap_or_default()
}

pub(crate) async fn apply(controls: &SystemControls, config: &Configuration) -> Result<(), String> {
    static SAVE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _save = SAVE.lock().await;
    let active = || tr("shell-network-active-session-required").to_owned();
    let payload = config
        .payload()
        .ok_or_else(|| tr("shell-network-proxy-invalid").to_owned())?;
    if load(controls).await.is_none() {
        return Err(tr("shell-network-proxy-unavailable").into());
    }
    let bus = crate::bus::system().await.ok_or_else(active)?;
    crate::session_activity::local_account(&bus, true)
        .await
        .ok_or_else(active)?;
    controls
        .run_with(
            "dconf",
            &["load", PATH],
            Some(&payload),
            Duration::from_secs(5),
        )
        .await
        .map_err(|_| tr("shell-network-proxy-save-failed").to_owned())?;
    if crate::desktop_session::mode() == crate::desktop_session::Mode::Installed {
        let values = config.environment();
        let pairs: Vec<_> = values
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        let mut arguments = vec!["--systemd"];
        arguments.extend(pairs.iter().map(String::as_str));
        controls
            .run_with(
                "dbus-update-activation-environment",
                &arguments,
                None,
                Duration::from_secs(5),
            )
            .await
            .map_err(|_| tr("shell-network-proxy-activation-failed").to_owned())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_host_or_port_is_named_and_an_unreachable_host_is_accepted() {
        let config = |host: &str, port: &str| Configuration {
            mode: Mode::Manual,
            host: host.into(),
            port: port.into(),
            ..Configuration::default()
        };
        assert!(config("proxy.invalid", "8080").valid());
        let wrong = config("not a valid host", "8080");
        assert!(!wrong.valid_host() && wrong.valid_port() && !wrong.valid());
        for port in ["notaport", "0", "65536", "80800000"] {
            let wrong = config("proxy.invalid", port);
            assert!(wrong.valid_host() && !wrong.valid_port() && !wrong.valid());
        }
    }

    #[test]
    fn proxy_modes_replace_the_manual_environment_and_admit_only_config_data() {
        let mut config = Configuration {
            mode: Mode::Manual,
            host: "2001:db8::5".into(),
            port: "3128".into(),
            bypass: "localhost, *.example.test, 192.0.2.0/24".into(),
            ..Configuration::default()
        };
        let written = config.payload().unwrap();
        let (read, explicit) = parse(&written);
        assert!(explicit);
        assert_eq!(read.mode, Mode::Manual);
        assert_eq!(
            read.environment()["http_proxy"],
            "http://[2001:db8::5]:3128"
        );
        assert_eq!(
            read.environment()["HTTPS_PROXY"],
            "http://[2001:db8::5]:3128"
        );
        assert_eq!(
            read.environment()["no_proxy"],
            "localhost,*.example.test,192.0.2.0/24"
        );

        config.host = "proxy.example/\nmode='none'".into();
        assert!(config.payload().is_none());
        config.mode = Mode::Automatic;
        config.pac = "https://[2001:db8::5]:8443/policy.pac".into();
        let (read, _) = parse(&config.payload().unwrap());
        assert_eq!(read.pac, config.pac);
        assert!(read.environment()["https_proxy"].is_empty());
        assert_eq!(read.environment()["GIO_USE_PROXY_RESOLVER"], "portal");
        config.pac = "https://credential@proxy.example/policy.pac".into();
        assert!(config.payload().is_none());
        config.mode = Mode::Off;
        assert_eq!(config.environment()["NO_PROXY"], "*");
        assert!(config.environment()["HTTP_PROXY"].is_empty());
    }
}
