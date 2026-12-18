use super::Port;
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use std::net::IpAddr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrlLaunch(String);

impl UrlLaunch {
    pub fn from_port(port: &Port) -> Result<Self, String> {
        if port.protocol != "tcp" || port.port == 0 {
            return Err(tr("shell-only-tcp-url-suggestions-can-be-opened").into());
        }
        let address: IpAddr = port
            .address
            .parse()
            .map_err(|_| tr("shell-the-listening-address-is-not-an-ip-address"))?;
        let host = match address {
            IpAddr::V4(ip) if ip.is_unspecified() => "127.0.0.1".to_owned(),
            IpAddr::V6(ip) if ip.is_unspecified() => "[::1]".to_owned(),
            IpAddr::V4(ip) => ip.to_string(),
            IpAddr::V6(ip) => format!("[{ip}]"),
        };
        let expected = format!("http://{host}:{}", port.port);
        if port.url.as_deref() != Some(expected.as_str()) {
            return Err(
                tr("shell-the-url-suggestion-does-not-match-this-listening-address").into(),
            );
        }
        Ok(Self(expected))
    }
    pub fn url(&self) -> &str {
        &self.0
    }
    pub fn start(self, token: Option<String>) -> Result<(), String> {
        if crate::desktop_session::mode().nested() {
            return Err(tr("shell-developer-launches-are-not-enabled-in-this-preview").into());
        }
        let mut command = std::process::Command::new("/usr/bin/xdg-open");
        command
            .arg(self.0)
            .current_dir("/")
            .env_remove("XDG_ACTIVATION_TOKEN")
            .env_remove("DESKTOP_STARTUP_ID");
        if let Some(token) = token {
            command.env("XDG_ACTIVATION_TOKEN", token);
        }
        let mut child = command.spawn().map_err(
            |error| tr!("shell-could-not-start-the-url-handler", "arg0" => format!("{:}", error)),
        )?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}
