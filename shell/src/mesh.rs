//! Private networks (Tailscale and NetBird): System1 installs and removes a provider package;
//! `dev.enzim.Mesh1` signs it in and out and reports its state.
use crate::{
    i18n::tr,
    system_settings::enzimos::{Backend, Planned, Refusal},
};
use serde::Deserialize;
use std::{path::PathBuf, time::Duration};

pub const SETTINGS_ROUTE: &str = "remote/mesh";
const SERVICE: &str = "dev.enzim.Mesh1";
const PATH: &str = "/dev/enzim/Mesh1";
/// System1's wire schema of `mesh-provider-change`.
const CHANGE_SCHEMA: u32 = 47;

/// What System1 says about each provider package.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Packages {
    pub available: bool,
    #[serde(default)]
    pub restart_first: bool,
    pub providers: Vec<Package>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Package {
    pub id: String,
    pub package: String,
    pub version: Option<String>,
    #[serde(default)]
    pub download_bytes: Option<u64>,
}

/// A provider's connection, as `dev.enzim.Mesh1` reports it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Network {
    pub id: String,
    pub installed: bool,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub dns_name: Option<String>,
    #[serde(default)]
    pub addresses: Vec<String>,
    #[serde(default)]
    pub expiry: Option<String>,
    #[serde(default)]
    pub peers: Peers,
    #[serde(default)]
    pub server: Option<String>,
    #[serde(default)]
    pub custom_server: bool,
    #[serde(default)]
    pub login_url: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Peers {
    pub online: u64,
    pub total: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Overview {
    pub providers: Vec<Network>,
    #[serde(default)]
    pub phone_link: bool,
}

impl Network {
    pub fn connected(&self) -> bool {
        self.state == "connected"
    }
    pub fn signed_in(&self) -> bool {
        matches!(self.state.as_str(), "connected" | "connecting" | "stopped")
    }
    pub fn expired(&self) -> bool {
        self.state == "expired"
    }
}

/// A provider's display name; upstream names in plain text.
pub fn title(id: &str) -> &'static str {
    match id {
        "tailscale" => "Tailscale",
        "netbird" => "NetBird",
        _ => "",
    }
}

/// What the provider's coordination server can see.
pub fn privacy_notice(id: &str) -> &'static str {
    match id {
        "netbird" => tr("shell-mesh-privacy-netbird"),
        _ => tr("shell-mesh-privacy-tailscale"),
    }
}

/// A change Settings asks System1 to review.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Install,
    Remove,
}

impl Change {
    fn wire(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Remove => "remove",
        }
    }
}

fn unavailable() -> String {
    tr("shell-the-enzimos-system-service-is-not-available").to_owned()
}

/// Read the provider packages, when System1 offers them.
pub async fn packages() -> Option<Packages> {
    let backend = Backend::connect().await?;
    if !backend
        .operations()
        .await
        .iter()
        .any(|operation| operation == "mesh-provider-change")
    {
        return None;
    }
    let result = backend.query("mesh-providers").await.ok()?;
    (result["schema"] == 1)
        .then(|| serde_json::from_value(result).ok())
        .flatten()
}

fn refusal(error: &Refusal) -> String {
    if let Refusal::Code(code) = error {
        return match code.as_str() {
            "ai-update-required" => tr("shell-driver-error-update-required").into(),
            "ai-component-unpublished" | "ai-component-repository-unavailable" => {
                tr("shell-mesh-error-unavailable").into()
            }
            "ai-component-trust-refused" => tr("shell-driver-error-trust").into(),
            "job-plan-changed" => tr("ai-component-review-changed").into(),
            _ => error.message(),
        };
    }
    error.message()
}

/// Ask System1 for the exact package changes, for review before approval.
///
/// # Errors
/// Returns a localized message when System1 cannot prepare a plan.
pub async fn plan(package: String, change: Change) -> Result<Planned, String> {
    let backend = Backend::connect().await.ok_or_else(unavailable)?;
    backend
        .plan(
            CHANGE_SCHEMA,
            "mesh-provider-change",
            Some(serde_json::json!({"package":package,"change":change.wire()})),
        )
        .await
        .map_err(|error| refusal(&error))
}

/// The packages and versions a reviewed plan installs or removes.
pub fn package_details(planned: &Planned, change: Change) -> Option<String> {
    let field = if change == Change::Remove {
        "removals"
    } else {
        "packages"
    };
    let rows = planned.reply["ai_component_review"][field].as_array()?;
    rows.iter()
        .map(|row| {
            Some(format!(
                "{} {}",
                row["name"].as_str()?,
                row["version"].as_str()?
            ))
        })
        .collect::<Option<Vec<_>>>()
        .map(|rows| rows.join(", "))
}

/// Run the reviewed plan after administrator approval.
///
/// # Errors
/// Returns a localized message if approval or the transaction fails.
pub async fn change(planned: Planned, change: Change) -> Result<(), String> {
    let backend = Backend::connect().await.ok_or_else(unavailable)?;
    let result = backend
        .finish(&planned, Duration::from_secs(1200))
        .await
        .map_err(|error| refusal(&error))?;
    match result["status"].as_str() {
        Some("installed") if change == Change::Install => Ok(()),
        Some("removed") if change == Change::Remove => Ok(()),
        Some("changed") => Err(tr("ai-component-review-changed").into()),
        Some("trust-refused") => Err(tr("shell-driver-error-trust").into()),
        Some("unavailable") => Err(tr("shell-mesh-error-unavailable").into()),
        Some("update-required") => Err(tr("shell-driver-error-update-required").into()),
        Some("busy") => {
            Err(tr("shell-enzimos-is-busy-with-another-change-try-again-in-a-moment").into())
        }
        _ => Err(tr("shell-mesh-error-failed").into()),
    }
}

async fn proxy() -> Result<zbus::Proxy<'static>, String> {
    let connection = zbus::Connection::system()
        .await
        .map_err(|_| tr("shell-mesh-error-service").to_owned())?;
    zbus::Proxy::new_owned(connection, SERVICE, PATH, SERVICE)
        .await
        .map_err(|_| tr("shell-mesh-error-service").to_owned())
}

fn mesh_refusal(error: &zbus::Error) -> String {
    let code = match error {
        zbus::Error::MethodError(_, Some(detail), _) => detail.as_str(),
        _ => "",
    };
    match code {
        "mesh-key-refused" => tr("shell-mesh-error-key"),
        "mesh-key-invalid" => tr("shell-mesh-error-key-format"),
        "mesh-server-unreachable" => tr("shell-mesh-error-server"),
        "mesh-server-url-invalid" | "mesh-server-url-insecure" => tr("shell-mesh-error-url"),
        "mesh-hostname-invalid" => tr("shell-mesh-error-hostname"),
        "mesh-busy" => tr("shell-enzimos-is-busy-with-another-change-try-again-in-a-moment"),
        "not-authorized" | "request-expired" => tr("shell-mesh-error-not-authorized"),
        _ => tr("shell-mesh-error-failed"),
    }
    .to_owned()
}

async fn call(method: &str, body: serde_json::Value) -> Result<serde_json::Value, String> {
    let proxy = proxy().await?;
    let reply: String = tokio::time::timeout(
        Duration::from_secs(300),
        proxy.call(method, &(body.to_string(),)),
    )
    .await
    .map_err(|_| tr("shell-mesh-error-failed").to_owned())?
    .map_err(|error| mesh_refusal(&error))?;
    serde_json::from_str(&reply).map_err(|_| tr("shell-mesh-error-failed").to_owned())
}

/// Read every provider's connection; `None` when the service is absent.
pub async fn read() -> Option<Overview> {
    let proxy = proxy().await.ok()?;
    let reply: String = tokio::time::timeout(Duration::from_secs(30), proxy.call("Query", &()))
        .await
        .ok()?
        .ok()?;
    let value: serde_json::Value = serde_json::from_str(&reply).ok()?;
    (value["schema"] == 1)
        .then(|| serde_json::from_value(value).ok())
        .flatten()
}

/// How to sign in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sign {
    pub provider: String,
    /// A Tailscale auth key or NetBird setup key; `None` signs in with the browser.
    pub key: Option<String>,
    pub server: Option<String>,
    pub hostname: Option<String>,
}

/// The result of a connection attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Connected {
    Done,
    /// Finish signing in on this page.
    Browser(String),
}

fn sealed_key(key: &str) -> Result<std::os::fd::OwnedFd, String> {
    use std::io::{Seek, SeekFrom, Write};
    let failed = || tr("shell-mesh-error-key-format").to_owned();
    let fd = rustix::fs::memfd_create(
        "enzimos-mesh-key",
        rustix::fs::MemfdFlags::CLOEXEC | rustix::fs::MemfdFlags::ALLOW_SEALING,
    )
    .map_err(|_| failed())?;
    rustix::fs::fchmod(&fd, rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR)
        .map_err(|_| failed())?;
    let mut file = std::fs::File::from(fd);
    file.write_all(key.trim().as_bytes())
        .and_then(|()| file.seek(SeekFrom::Start(0)).map(|_| ()))
        .map_err(|_| failed())?;
    rustix::fs::fcntl_add_seals(
        &file,
        rustix::fs::SealFlags::SEAL
            | rustix::fs::SealFlags::GROW
            | rustix::fs::SealFlags::SHRINK
            | rustix::fs::SealFlags::WRITE,
    )
    .map_err(|_| failed())?;
    // Mesh1 accepts only a read-only description of the sealed file.
    let readonly = std::fs::File::open(format!(
        "/proc/self/fd/{}",
        std::os::fd::AsRawFd::as_raw_fd(&file)
    ))
    .map_err(|_| failed())?;
    Ok(readonly.into())
}

/// Sign the computer in to a provider after administrator approval.
///
/// # Errors
/// Returns a localized message when the key, server or approval is refused.
pub async fn connect(sign: Sign) -> Result<Connected, String> {
    let body = serde_json::json!({
        "provider": sign.provider,
        "server": sign.server.filter(|s| !s.trim().is_empty()).map(|s| s.trim().to_owned()),
        "hostname": sign.hostname.filter(|s| !s.trim().is_empty()).map(|s| s.trim().to_owned()),
    });
    let reply = match &sign.key {
        Some(key) => {
            let fd = sealed_key(key)?;
            let proxy = proxy().await?;
            let reply: String = tokio::time::timeout(
                Duration::from_secs(300),
                proxy.call(
                    "ConnectWithKey",
                    &(body.to_string(), zbus::zvariant::Fd::from(&fd)),
                ),
            )
            .await
            .map_err(|_| tr("shell-mesh-error-failed").to_owned())?
            .map_err(|error| mesh_refusal(&error))?;
            serde_json::from_str::<serde_json::Value>(&reply)
                .map_err(|_| tr("shell-mesh-error-failed").to_owned())?
        }
        None => call("Connect", body).await?,
    };
    match (reply["status"].as_str(), reply["url"].as_str()) {
        (Some("login-url"), Some(url))
            if url.starts_with("https://") || url.starts_with("http://") =>
        {
            Ok(Connected::Browser(url.to_owned()))
        }
        (Some("connected"), _) => Ok(Connected::Done),
        _ => Err(tr("shell-mesh-error-failed").into()),
    }
}

/// A change to a signed-in provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Disconnect,
    Logout,
    PrepareRemoval,
}

/// Run `action` for `provider` after administrator approval.
///
/// # Errors
/// Returns a localized message when approval or the provider refuses.
pub async fn act(provider: String, action: Action) -> Result<(), String> {
    let method = match action {
        Action::Disconnect => "Disconnect",
        Action::Logout => "Logout",
        Action::PrepareRemoval => "PrepareRemoval",
    };
    call(method, serde_json::json!({"provider": provider}))
        .await
        .map(drop)
}

/// Open or close Phone Link over private networks.
///
/// # Errors
/// Returns a localized message when approval or the firewall refuses.
pub async fn set_phone_link(on: bool) -> Result<(), String> {
    call("SetPhoneLink", serde_json::json!({"on": on}))
        .await
        .map(drop)
}

/// A notification about a provider that needs the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Signed out by the provider; sign in again.
    SignIn(String),
    /// The node key expires soon: provider and date.
    Expiring(String, String),
}

/// Days before a key expiry to announce it.
const EXPIRY_NOTICE_DAYS: i64 = 7;

/// Days since 1970-01-01 of an RFC 3339 date (`YYYY-MM-DD…`).
fn day_number(text: &str) -> Option<i64> {
    let (year, rest) = text.get(..10)?.split_once('-')?;
    let (month, day) = rest.split_once('-')?;
    let (year, month, day) = (
        year.parse::<i64>().ok()?,
        month.parse::<i64>().ok()?,
        day.parse::<i64>().ok()?,
    );
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Days from civil (proleptic Gregorian).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

fn days_until(expiry: &str, today: i64) -> Option<i64> {
    Some(day_number(expiry)? - today)
}

fn today() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_secs() / 86_400).unwrap_or(0)
        })
}

/// Decide what to announce, once per provider state and expiry.
fn decide(overview: &Overview, announced: &mut Vec<String>, today: i64) -> Option<Notice> {
    for network in overview.providers.iter().filter(|n| n.installed) {
        let (key, notice) = if network.expired() || network.state == "needs-login" {
            // A never-signed-in provider waits quietly; only a lost sign-in is announced.
            if network.expiry.is_none() && !network.expired() {
                continue;
            }
            (
                format!(
                    "{}:sign-in:{}",
                    network.id,
                    network.expiry.clone().unwrap_or_default()
                ),
                Notice::SignIn(network.id.clone()),
            )
        } else if network.signed_in()
            && let Some(expiry) = &network.expiry
            && days_until(expiry, today)
                .is_some_and(|days| (0..=EXPIRY_NOTICE_DAYS).contains(&days))
        {
            (
                format!("{}:expiring:{expiry}", network.id),
                Notice::Expiring(
                    network.id.clone(),
                    expiry.get(..10).unwrap_or(expiry).to_owned(),
                ),
            )
        } else {
            continue;
        };
        if !announced.contains(&key) {
            announced.push(key);
            if announced.len() > 16 {
                announced.remove(0);
            }
            return Some(notice);
        }
    }
    None
}

fn notice_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
        })?;
    Some(base.join("enzimos/mesh-notice.json"))
}

fn any_installed() -> bool {
    ["/usr/bin/tailscale", "/usr/bin/netbird"]
        .iter()
        .any(|path| std::path::Path::new(path).is_file())
}

/// Wait for the next private network notification.
pub async fn next_notice() -> Option<Notice> {
    if crate::desktop_session::mode() != crate::desktop_session::Mode::Installed
        || crate::desktop_session::remote()
    {
        return None;
    }
    let path = notice_path()?;
    loop {
        if any_installed()
            && let Some(overview) = read().await
        {
            let mut announced: Vec<String> = std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default();
            if let Some(notice) = decide(&overview, &mut announced, today()) {
                enzui_core::atomic_state::save_atomic_raw(
                    &path,
                    &serde_json::to_vec(&announced).ok()?,
                )
                .ok()?;
                return Some(notice);
            }
        }
        tokio::time::sleep(Duration::from_secs(30 * 60)).await;
    }
}

/// `ENZUI_DEMO_MESH`: `none` (nothing installed), `installed`, `connected` (the default) or
/// `expired`.
pub fn demo() -> (Packages, Overview) {
    let scenario = std::env::var("ENZUI_DEMO_MESH").unwrap_or_default();
    let installed = scenario != "none";
    let packages = Packages {
        available: true,
        restart_first: false,
        providers: vec![
            Package {
                id: "tailscale".into(),
                package: "tailscale".into(),
                version: installed.then(|| "1.104.5-1".into()),
                download_bytes: Some(33_400_000),
            },
            Package {
                id: "netbird".into(),
                package: "netbird".into(),
                version: None,
                download_bytes: Some(14_800_000),
            },
        ],
    };
    let tailscale = match scenario.as_str() {
        "none" => Network {
            id: "tailscale".into(),
            ..Network::default()
        },
        "installed" => Network {
            id: "tailscale".into(),
            installed: true,
            state: "needs-login".into(),
            ..Network::default()
        },
        expired_or_connected => Network {
            id: "tailscale".into(),
            installed: true,
            state: if expired_or_connected == "expired" {
                "expired"
            } else {
                "connected"
            }
            .into(),
            name: Some("laptop".into()),
            dns_name: Some("laptop.tail1a2b.ts.net".into()),
            addresses: vec!["100.101.102.103".into(), "fd7a:115c:a1e0::6a01:6667".into()],
            expiry: Some(
                if expired_or_connected == "expired" {
                    "2020-01-01T10:00:00Z"
                } else {
                    "2031-03-14T10:00:00Z"
                }
                .into(),
            ),
            peers: Peers {
                online: 4,
                total: 6,
            },
            ..Network::default()
        },
    };
    (
        packages,
        Overview {
            providers: vec![
                tailscale,
                Network {
                    id: "netbird".into(),
                    ..Network::default()
                },
            ],
            phone_link: true,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network(state: &str, expiry: Option<&str>) -> Overview {
        Overview {
            providers: vec![Network {
                id: "tailscale".into(),
                installed: true,
                state: state.into(),
                expiry: expiry.map(str::to_owned),
                ..Network::default()
            }],
            phone_link: true,
        }
    }

    #[test]
    fn a_lost_sign_in_and_a_near_expiry_are_announced_once() {
        let now = day_number("2031-03-10").unwrap();
        assert_eq!(day_number("1970-01-02"), Some(1));
        let mut announced = Vec::new();
        let soon = network("connected", Some("2031-03-14T10:00:00Z"));
        assert_eq!(
            decide(&soon, &mut announced, now),
            Some(Notice::Expiring("tailscale".into(), "2031-03-14".into()))
        );
        assert_eq!(decide(&soon, &mut announced, now), None, "once");
        let expired = network("expired", Some("2031-03-14T10:00:00Z"));
        assert_eq!(
            decide(&expired, &mut announced, now),
            Some(Notice::SignIn("tailscale".into()))
        );
        let far = network("connected", Some("2031-09-01T00:00:00Z"));
        assert_eq!(decide(&far, &mut Vec::new(), now), None, "not yet");
        let fresh = network("needs-login", None);
        assert_eq!(
            decide(&fresh, &mut Vec::new(), now),
            None,
            "a provider never signed in is not nagged about"
        );
    }

    #[test]
    fn the_query_reply_parses() {
        let value = serde_json::json!({"schema":1,"phone_link":true,"providers":[
            {"id":"tailscale","installed":true,"interface":"tailscale0","state":"connected",
             "name":"laptop","dns_name":"laptop.tail1a2b.ts.net","addresses":["100.101.102.103"],
             "expiry":null,"peers":{"online":2,"total":3},"server":null,"custom_server":false,
             "login_url":null,"phone_link":true},
            {"id":"netbird","installed":false}]});
        let overview: Overview = serde_json::from_value(value).unwrap();
        assert!(overview.providers[0].connected());
        assert!(!overview.providers[1].installed);
        assert_eq!(overview.providers[0].peers.online, 2);
    }
}
