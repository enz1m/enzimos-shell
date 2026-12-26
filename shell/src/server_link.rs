//! enzimOS Server pairing through Server Link (`dev.enzim.ServerLink1`), the
//! session service that keeps each paired server's certificate in the
//! keyring and brings its shares, AI and notifications to this computer.

use serde::Deserialize;

const NAME: &str = "dev.enzim.ServerLink1";
const PATH: &str = "/dev/enzim/ServerLink1";
/// The kind of AI provider a paired server is to the AI gateway.
pub const AI_KIND: &str = "enzimos-server";
const BINARY: &str = "/usr/bin/enzimos-server-link";

/// Features a pairing can turn on, as Server Link names them.
pub const FEATURES: [&str; 4] = ["backups", "files", "ai", "notifications"];

/// Whether Server Link is installed.
#[must_use]
pub fn available() -> bool {
    std::path::Path::new(BINARY).exists()
}

/// A paired server, as `List` reports it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub host: String,
    pub account: String,
    pub device_name: String,
    /// The server's id for this computer, which names its backup repository.
    pub device_id: String,
    pub features: Vec<String>,
    pub online: bool,
    /// The server removed this computer.
    pub removed: bool,
    /// Which side is too old to work with the other: `computer` or `server`.
    pub update: Option<String>,
    pub backups_ready: bool,
    pub backups: Vec<Repository>,
    /// Whether this computer's system backups go to the server. Settings fills
    /// it in from System1.
    #[serde(skip)]
    pub backs_up: bool,
    pub ai_models: Vec<String>,
    pub shares: Vec<Share>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Share {
    pub name: String,
    pub read_only: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Repository {
    pub id: String,
    pub device_name: String,
    pub own: bool,
    pub used_bytes: u64,
}

/// A server announcing itself on the network.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Nearby {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub addresses: Vec<String>,
    pub paired: bool,
}

/// A pairing waiting for the code the server shows.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Started {
    pub pairing_id: String,
    pub fingerprint: String,
    pub expires_at: i64,
    /// The server's host name.
    pub server: String,
}

/// Why a call failed, in the terms the page shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    WrongCredentials,
    SecondFactorRequired,
    CodeMismatch,
    Unreachable(String),
    UpdateComputer,
    UpdateServer,
    Other(String),
}

impl Failure {
    /// A sentence for the person.
    #[must_use]
    pub fn message(&self) -> String {
        use crate::i18n::tr;
        match self {
            Self::WrongCredentials => tr("shell-servers-wrong-credentials").to_owned(),
            Self::SecondFactorRequired => tr("shell-servers-second-factor-needed").to_owned(),
            Self::CodeMismatch => tr("shell-servers-code-mismatch").to_owned(),
            Self::Unreachable(_) => tr("shell-servers-unreachable").to_owned(),
            Self::UpdateComputer => tr("shell-servers-computer-too-old").to_owned(),
            Self::UpdateServer => tr("shell-servers-server-too-old").to_owned(),
            Self::Other(message) => message.clone(),
        }
    }
}

fn failure(error: zbus::Error) -> Failure {
    match &error {
        zbus::Error::MethodError(name, message, _) => {
            let message = message.clone().unwrap_or_default();
            match name.as_str().rsplit('.').next().unwrap_or_default() {
                "WrongCredentials" => Failure::WrongCredentials,
                "SecondFactorRequired" => Failure::SecondFactorRequired,
                "CodeMismatch" => Failure::CodeMismatch,
                "Unreachable" => Failure::Unreachable(message),
                "UpdateComputer" => Failure::UpdateComputer,
                "UpdateServer" => Failure::UpdateServer,
                // The server's own error code: not a sentence for people.
                "Refused" | "Failed" => {
                    Failure::Other(crate::i18n::tr("shell-servers-refused").to_owned())
                }
                _ if name
                    .as_str()
                    .starts_with("org.freedesktop.DBus.Error.Service") =>
                {
                    Failure::Other(crate::i18n::tr("shell-servers-not-running").to_owned())
                }
                _ => Failure::Other(message),
            }
        }
        _ => Failure::Other(error.to_string()),
    }
}

async fn call<B>(method: &str, body: &B) -> Result<zbus::Message, Failure>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let connection = zbus::Connection::session()
        .await
        .map_err(|e| Failure::Other(e.to_string()))?;
    connection
        .call_method(Some(NAME), PATH, Some(NAME), method, body)
        .await
        .map_err(failure)
}

async fn text<B>(method: &str, body: &B) -> Result<String, Failure>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    call(method, body)
        .await?
        .body()
        .deserialize::<String>()
        .map_err(|e| Failure::Other(e.to_string()))
}

/// The paired servers.
pub async fn list() -> Result<Vec<Server>, Failure> {
    serde_json::from_str(&text("List", &()).await?).map_err(|e| Failure::Other(e.to_string()))
}

/// Servers on the network, found in about three seconds.
pub async fn discover() -> Result<Vec<Nearby>, Failure> {
    serde_json::from_str(&text("Discover", &()).await?).map_err(|e| Failure::Other(e.to_string()))
}

/// A sealed memory file with the password, as Server Link takes it.
fn sealed(secret: &str) -> Result<std::os::fd::OwnedFd, Failure> {
    use rustix::fs::{MemfdFlags, SealFlags};
    use std::io::{Seek, SeekFrom, Write};
    let fail = |e: std::io::Error| Failure::Other(e.to_string());
    let fd = rustix::fs::memfd_create(
        "enzimos-server-password",
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )
    .map_err(|e| fail(e.into()))?;
    let mut file = std::fs::File::from(fd);
    file.write_all(secret.as_bytes()).map_err(fail)?;
    file.seek(SeekFrom::Start(0)).map_err(fail)?;
    rustix::fs::fcntl_add_seals(
        &file,
        SealFlags::WRITE | SealFlags::GROW | SealFlags::SHRINK | SealFlags::SEAL,
    )
    .map_err(|e| fail(e.into()))?;
    Ok(std::os::fd::OwnedFd::from(file))
}

/// Signs in to `address` with the account; the server then shows a code.
pub async fn start_pairing(
    address: String,
    account: String,
    password: String,
    second_factor: String,
    device_name: String,
) -> Result<Started, Failure> {
    let fd = sealed(&password)?;
    drop(password);
    let reply = text(
        "StartPairing",
        &(
            address.as_str(),
            account.as_str(),
            zbus::zvariant::Fd::from(&fd),
            second_factor.as_str(),
            device_name.as_str(),
        ),
    )
    .await?;
    serde_json::from_str(&reply).map_err(|e| Failure::Other(e.to_string()))
}

/// Finishes a pairing with the code the person typed; returns the server's id.
pub async fn finish_pairing(
    pairing_id: String,
    code: String,
    features: Vec<String>,
) -> Result<String, Failure> {
    text(
        "FinishPairing",
        &(pairing_id.as_str(), code.as_str(), features),
    )
    .await
}

pub async fn cancel_pairing(pairing_id: String) {
    let _ = call("CancelPairing", &(pairing_id.as_str(),)).await;
}

pub async fn set_features(id: String, features: Vec<String>) -> Result<(), Failure> {
    call("SetFeatures", &(id.as_str(), features))
        .await
        .map(|_| ())
}

/// The system backup destination for a paired server: the `share` of a
/// `BackupRemoteShareSetup` call and the device identity, sealed.
pub async fn system_backup_destination(
    id: String,
) -> Result<(serde_json::Value, std::os::fd::OwnedFd), Failure> {
    let reply = call("SystemBackupDestination", &(id.as_str(),)).await?;
    let (share, fd): (String, zbus::zvariant::OwnedFd) = reply
        .body()
        .deserialize()
        .map_err(|e| Failure::Other(e.to_string()))?;
    let share = serde_json::from_str(&share).map_err(|e| Failure::Other(e.to_string()))?;
    Ok((share, fd.into()))
}

pub async fn forget(id: String) -> Result<(), Failure> {
    call("ForgetServer", &(id.as_str(),)).await.map(|_| ())
}

pub async fn open_dashboard(id: String) -> Result<(), Failure> {
    call("OpenDashboard", &(id.as_str(),)).await.map(|_| ())
}

/// The name of the paired server behind the AI provider `id`, or a general one
/// when it is no longer paired. `None` for every other provider.
#[must_use]
pub fn ai_title(id: &str) -> Option<&'static str> {
    use std::{collections::BTreeMap, sync::Mutex, time::SystemTime};
    // A renamed server rewrites its file and keeps its id.
    static NAMES: Mutex<BTreeMap<String, (SystemTime, &'static str)>> = Mutex::new(BTreeMap::new());
    ai_id(id).then(|| {
        let general = crate::i18n::tr("shell-servers-enzimos-server");
        let Some(changed) = ai_path(id)
            .and_then(|path| std::fs::metadata(path).ok())
            .and_then(|file| file.modified().ok())
        else {
            return general;
        };
        let mut names = NAMES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((read, name)) = names.get(id)
            && *read == changed
        {
            return *name;
        }
        let Some(name) = ai_provider(id)
            .and_then(|provider| {
                provider["providers"][id]["label"]
                    .as_str()
                    .map(str::to_owned)
            })
            .filter(|name| !name.is_empty() && !name.contains(char::is_control))
        else {
            return general;
        };
        let name: &'static str = Box::leak(name.into_boxed_str());
        names.insert(id.to_owned(), (changed, name));
        name
    })
}

/// Whether a paired server offers its AI as provider `id`.
#[must_use]
pub fn offers_ai(id: &str) -> bool {
    ai_id(id) && ai_provider(id).is_some()
}

/// Whether any paired server offers its AI.
#[must_use]
pub fn any_ai() -> bool {
    ai_path("")
        .and_then(|path| std::fs::read_dir(path.parent()?).ok())
        .is_some_and(|entries| {
            entries.flatten().any(|entry| {
                std::path::Path::new(&entry.file_name())
                    .file_stem()
                    .and_then(std::ffi::OsStr::to_str)
                    .is_some_and(offers_ai)
            })
        })
}

fn ai_id(id: &str) -> bool {
    id.strip_prefix("server-")
        .is_some_and(|id| id.len() == 16 && id.bytes().all(|c| c.is_ascii_hexdigit()))
}

fn ai_path(id: &str) -> Option<std::path::PathBuf> {
    Some(crate::local_ai::providers_path()?.with_file_name(format!("ai-providers.d/{id}.json")))
}

/// What Server Link tells the AI gateway about the server behind `id`.
fn ai_provider(id: &str) -> Option<serde_json::Value> {
    serde_json::from_slice(&std::fs::read(ai_path(id)?).ok()?).ok()
}

/// This computer's name, offered to the server as the device's name.
#[must_use]
pub fn device_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_owned())
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "enzimOS".to_owned())
}

/// Whether a typed code has its six digits.
#[must_use]
pub fn code_complete(code: &str) -> bool {
    code.chars().filter(char::is_ascii_digit).count() == 6
        && code
            .chars()
            .all(|c| c.is_ascii_digit() || c == ' ' || c == '-')
}

/// A feature's name in a JSON list Server Link returned.
#[must_use]
pub fn has(features: &[String], feature: &str) -> bool {
    features.iter().any(|f| f == feature)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        assert!(code_complete("482 913"));
        assert!(code_complete("482913"));
        assert!(!code_complete("48291"));
        assert!(!code_complete("48291a"));
    }

    #[test]
    fn ai_providers_of_servers() {
        let id = "server-00112233445566ff";
        assert!(ai_title(id).is_some());
        for id in ["server-mine", "openai", "server-00112233445566fg"] {
            assert!(ai_title(id).is_none(), "{id}");
        }
        assert!(!offers_ai(id), "it is not paired");
    }

    #[test]
    fn list_entries() {
        let server: Server = serde_json::from_value(serde_json::json!({
            "id": "ab", "name": "tower", "host": "tower.local", "account": "anna",
            "features": ["files", "ai"], "online": true, "update": "server", "shares": [{"name": "photos", "readOnly": false}]
        }))
        .unwrap();
        assert_eq!(server.name, "tower");
        assert!(has(&server.features, "ai"));
        assert!(!has(&server.features, "backups"));
        assert_eq!(server.shares[0].name, "photos");
        assert_eq!(server.update.as_deref(), Some("server"));
    }
}
