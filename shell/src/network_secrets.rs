//! NetworkManager secret-agent requests bound to its verified root-owned bus identity.
//!
//! Answers return over D-Bus without persistence or logging. Cancellation, expiry or
//! service-owner replacement withdraws pending questions.

use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzui_security::secret::SecretText;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const AGENT_PATH: &str = "/org/freedesktop/NetworkManager/SecretAgent";
const IDENTIFIER: &str = "dev.enzim.network-secrets";
// NetworkManager gives up on an agent after two minutes.
const DEADLINE: Duration = Duration::from_secs(110);

const ALLOW_INTERACTION: u32 = 0x1;
const REQUEST_NEW: u32 = 0x2;
// Bounds on what one request may carry, checked before anything is queued.
const MAX_PENDING: usize = 4;
const MAX_HINTS: usize = 32;
const MAX_HINT_BYTES: usize = 1024;
const MAX_FIELDS: usize = 8;

/// One thing to type.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub key: String,
    pub label: String,
    pub secret: bool,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    Service(String),
    User(String),
    MissingUser,
}

impl Notice {
    pub fn text(&self) -> String {
        match self {
            Self::Service(text) => text.clone(),
            Self::User(user) => tr!("shell-signing-in-as", "arg0" => user.clone()),
            Self::MissingUser => tr("shell-this-vpn-has-no-sign-in-name-yet-add-it-in-settings-network-vpn-then-connect").into(),
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub id: u64,
    /// The connection's name, as the person saved it.
    pub connection: String,
    pub kind: Kind,
    /// Extra words the VPN service sent with its question, if any.
    pub message: Option<Notice>,
    /// The previous answer was refused.
    pub retry: bool,
    pub fields: Vec<Field>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Wifi,
    Enterprise,
    Vpn,
    Other,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Ask(Ask),
    Done { id: u64 },
    Unavailable(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Answer {
        id: u64,
        values: Vec<(String, SecretText)>,
    },
    Cancel {
        id: u64,
    },
}

use crate::dialog_process::{Prompt, Reply, Route};
impl Prompt for Event {
    type Command = Command;
    const BINARY: &'static str = "enzimos-network-secrets";
    fn route(&self) -> Route {
        match self {
            Self::Ask(request) => Route::Start(request.id),
            Self::Done { id } => Route::End(*id),
            Self::Unavailable(_) => Route::Unavailable,
        }
    }
    fn command(id: u64, reply: Reply) -> Command {
        match reply {
            Reply::Fields(values) => Command::Answer { id, values },
            _ => Command::Cancel { id },
        }
    }
    fn reply(command: Command) -> Reply {
        match command {
            Command::Answer { values, .. } => Reply::Fields(values),
            Command::Cancel { .. } => Reply::Cancel,
        }
    }
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.NetworkManager.SecretAgent")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    PermissionDenied(String),
    UserCanceled(String),
    NoSecrets(String),
    AgentCanceled(String),
}

type Settings = HashMap<String, HashMap<String, OwnedValue>>;
type Pending = Arc<Mutex<BTreeMap<u64, (String, String, mpsc::UnboundedSender<Command>)>>>;
type Owner = Arc<Mutex<Option<String>>>;

struct Agent {
    events: mpsc::UnboundedSender<Event>,
    pending: Pending,
    next: Mutex<u64>,
    owner: Owner,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Agent {
    // Only the verified NetworkManager may ask, cancel, save or delete.
    fn check(&self, header: &zbus::message::Header<'_>) -> Result<(), AgentError> {
        let sender = header.sender().map(zbus::names::UniqueName::as_str);
        match lock(&self.owner).as_deref() {
            Some(owner) if sender == Some(owner) => Ok(()),
            _ => Err(AgentError::PermissionDenied(
                tr("shell-only-networkmanager-may-ask-this-agent").into(),
            )),
        }
    }
}

fn withdraw(owner: &Owner, pending: &Pending) {
    *lock(owner) = None;
    for (id, (_, _, tx)) in lock(pending).iter() {
        let _ = tx.send(Command::Cancel { id: *id });
    }
}

fn bounded(hints: &[String]) -> bool {
    hints.len() <= MAX_HINTS && hints.iter().all(|hint| hint.len() <= MAX_HINT_BYTES)
}

fn text(settings: &Settings, setting: &str, key: &str) -> Option<String> {
    let value = settings.get(setting)?.get(key)?;
    String::try_from(value.try_clone().ok()?).ok()
}

fn vpn_data(settings: &Settings) -> HashMap<String, String> {
    settings
        .get("vpn")
        .and_then(|vpn| vpn.get("data"))
        .and_then(|value| HashMap::<String, String>::try_from(value.try_clone().ok()?).ok())
        .unwrap_or_default()
}

fn field(key: &str, label: &'static str, secret: bool) -> Field {
    Field {
        key: key.into(),
        label: label.into(),
        secret,
    }
}

/// Builds questions from NetworkManager hints or connection settings; unsupported sign-in
/// returns an error.
pub fn fields(
    settings: &Settings,
    setting: &str,
    hints: &[String],
) -> Result<(Kind, Option<Notice>, Vec<Field>), String> {
    let mut message = None;
    let mut named = Vec::new();
    for hint in hints {
        if let Some(text) = hint.strip_prefix("x-vpn-message:") {
            message = Some(Notice::Service(text.chars().take(400).collect()));
        } else if !hint.starts_with("x-") && !hint.is_empty() && hint.len() <= 64 {
            named.push(hint.clone());
        }
    }
    let label = |key: &str| match key {
        "password" => "shell-password",
        "psk" => "shell-wi-fi-password",
        "cert-pass" => "shell-certificate-password",
        "challenge-response" => "shell-one-time-code",
        "pin" => "PIN",
        "private-key" => "shell-private-key",
        "Xauth password" => "shell-password",
        "IPSec secret" => "shell-shared-secret",
        _ => "shell-secret",
    };
    match setting {
        "vpn" => {
            let service = text(settings, "vpn", "service-type").unwrap_or_default();
            if service.ends_with(".openconnect") {
                return Err(tr(
                    "shell-this-vpn-signs-in-through-a-web-page-which-is-not-supported-yet",
                )
                .into());
            }
            let data = vpn_data(settings);
            let mut wanted: Vec<String> = named.clone();
            if wanted.is_empty() && service.ends_with(".openvpn") {
                if let Some("password" | "password-tls") =
                    data.get("connection-type").map(String::as_str)
                {
                    wanted.push("password".into());
                }
                if data
                    .get("cert-pass-flags")
                    .is_some_and(|flags| flags != "4")
                    && data.contains_key("key")
                {
                    wanted.push("cert-pass".into());
                }
                if data.contains_key("static-challenge") {
                    wanted.push("challenge-response".into());
                }
            }
            if wanted.is_empty() {
                wanted.push("password".into());
            }
            let mut fields: Vec<Field> = wanted
                .iter()
                .map(|key| field(key, label(key), true))
                .collect();
            if let Some(user) = data.get("username").filter(|u| !u.is_empty()) {
                message.get_or_insert_with(|| Notice::User(user.chars().take(64).collect()));
            } else if service.ends_with(".openvpn")
                && matches!(
                    data.get("connection-type").map(String::as_str),
                    Some("password" | "password-tls")
                )
            {
                // NetworkManager takes the name from the profile only, so no
                // password can succeed until it is set.
                message = Some(Notice::MissingUser);
            }
            fields.dedup_by(|a, b| a.key == b.key);
            Ok((Kind::Vpn, message, fields))
        }
        "802-11-wireless-security" => {
            let management = text(settings, setting, "key-mgmt").unwrap_or_default();
            let key = if management == "none" {
                "wep-key0"
            } else {
                "psk"
            };
            Ok((
                Kind::Wifi,
                message,
                vec![field(key, "shell-wi-fi-password", true)],
            ))
        }
        "802-1x" => {
            let tls = named.iter().any(|key| key == "private-key-password")
                || settings
                    .get(setting)
                    .and_then(|section| section.get("eap"))
                    .and_then(|value| Vec::<String>::try_from(value.try_clone().ok()?).ok())
                    .is_some_and(|methods| methods == ["tls"]);
            let credential = if tls {
                field(
                    "private-key-password",
                    "shell-wired-private-key-password",
                    true,
                )
            } else {
                field("password", "shell-password", true)
            };
            Ok((Kind::Enterprise, message, vec![credential]))
        }
        "wireguard" => Ok((
            Kind::Vpn,
            message,
            vec![field("private-key", "shell-private-key", true)],
        )),
        _ if !named.is_empty() => Ok((
            Kind::Other,
            message,
            named
                .iter()
                .map(|key| field(key, label(key), true))
                .collect(),
        )),
        _ => Err(
            tr("shell-this-connection-asks-for-a-kind-of-secret-this-desktop-cannot-ask-for")
                .into(),
        ),
    }
}

/// The sign-in program of VPN plugins that need their own (OpenConnect's
/// servers sign in through web forms or SAML pages), from the plugin's
/// registration file.
fn auth_dialog(service: &str) -> Option<std::path::PathBuf> {
    if !service.ends_with(".openconnect") {
        return None;
    }
    let dir = std::fs::read_dir("/usr/lib/NetworkManager/VPN").ok()?;
    for entry in dir.flatten().take(64) {
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        if !text
            .lines()
            .any(|l| l.trim() == format!("service={service}"))
        {
            continue;
        }
        let path = text
            .lines()
            .find_map(|l| l.trim().strip_prefix("auth-dialog="))
            .map(|p| std::path::PathBuf::from(p.trim()))
            .filter(|p| p.is_absolute() && p.is_file())?;
        return Some(path);
    }
    None
}

/// The stdin of NetworkManager's VPN sign-in program protocol: the
/// connection's data and existing secrets, then `DONE`.
fn auth_dialog_input(data: &HashMap<String, String>) -> String {
    use std::fmt::Write as _;
    let mut input = String::new();
    let mut pairs: Vec<(&String, &String)> = data.iter().collect();
    pairs.sort();
    for (key, value) in pairs {
        if key.contains('\n') || value.contains('\n') {
            continue;
        }
        let _ = write!(input, "DATA_KEY={key}\nDATA_VAL={value}\n\n");
    }
    input.push_str("DONE\n\n");
    input
}

/// The program's answer: `key\nvalue\n` pairs ending with an empty line.
fn auth_dialog_output(output: &str) -> Vec<(String, SecretText)> {
    let mut values = Vec::new();
    let mut lines = output.lines();
    while let Some(key) = lines.next() {
        if key.is_empty() {
            break;
        }
        let Some(value) = lines.next() else { break };
        if key.len() <= 128 && value.len() <= 16 * 1024 && values.len() < 32 {
            values.push((key.to_owned(), SecretText::new(value.to_owned())));
        }
    }
    values
}

/// Run the plugin's sign-in program and return the secrets it produced.
async fn vpn_request(
    dialog: &std::path::Path,
    connection: &Settings,
    retry: bool,
    commands: &mut mpsc::UnboundedReceiver<Command>,
    deadline: tokio::time::Instant,
) -> Result<Settings, AgentError> {
    let uuid = text(connection, "connection", "uuid").unwrap_or_default();
    let name = text(connection, "connection", "id").unwrap_or_default();
    let service = text(connection, "vpn", "service-type").unwrap_or_default();
    let mut command = tokio::process::Command::new(dialog);
    command.args(["-u", &uuid, "-n", &name, "-s", &service, "-i"]);
    if retry {
        command.arg("-r");
    }
    let mut child = command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| {
            AgentError::NoSecrets(
                tr(if dialog.exists() {
                    "shell-the-vpn-sign-in-program-could-not-be-started"
                } else {
                    "shell-the-vpn-sign-in-program-is-not-installed"
                })
                .into(),
            )
        })?;
    let failure = tokio::select! {
        biased;
        _=commands.recv()=>"shell-the-sign-in-was-cancelled",
        ()=tokio::time::sleep_until(deadline)=>"shell-nobody-answered-in-time",
        result=exchange_vpn(&mut child,connection)=>return result,
    };
    let _ = tokio::time::timeout(Duration::from_secs(1), child.kill()).await;
    Err(AgentError::AgentCanceled(
        crate::i18n::service_label(failure).into(),
    ))
}

async fn exchange_vpn(
    child: &mut tokio::process::Child,
    connection: &Settings,
) -> Result<Settings, AgentError> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| AgentError::NoSecrets(tr("shell-the-vpn-sign-in-did-not-finish").into()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| AgentError::NoSecrets(tr("shell-the-vpn-sign-in-did-not-finish").into()))?;
    tokio::time::timeout(
        Duration::from_secs(5),
        stdin.write_all(auth_dialog_input(&vpn_data(connection)).as_bytes()),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .ok_or_else(|| AgentError::NoSecrets(tr("shell-the-vpn-sign-in-did-not-finish").into()))?;
    let read = async {
        let mut reader = tokio::io::BufReader::new(stdout).lines();
        let mut text = String::new();
        let mut previous_empty = false;
        while let Ok(Some(line)) = reader.next_line().await {
            if line.is_empty() && (previous_empty || text.is_empty()) {
                break;
            }
            previous_empty = line.is_empty();
            text.push_str(&line);
            text.push('\n');
            if text.len() > 64 * 1024 {
                break;
            }
        }
        SecretText::new(text)
    };
    let output = read.await;
    let _ = stdin.write_all(b"QUIT\n\n").await;
    drop(stdin);
    let _ = child.wait().await;
    let values = auth_dialog_output(output.expose_secret());
    if values.is_empty() {
        return Err(AgentError::UserCanceled(
            crate::i18n::service_label("shell-the-sign-in-was-cancelled").into(),
        ));
    }
    Ok(reply("vpn", &values))
}

fn reply(setting: &str, values: &[(String, SecretText)]) -> Settings {
    let mut inner: HashMap<String, OwnedValue> = HashMap::new();
    if setting == "vpn" {
        let secrets: HashMap<&str, &str> = values
            .iter()
            .map(|(key, value)| (key.as_str(), value.expose_secret()))
            .collect();
        if let Ok(value) = OwnedValue::try_from(Value::from(secrets)) {
            inner.insert("secrets".into(), value);
        }
    } else {
        for (key, value) in values {
            if let Ok(value) = OwnedValue::try_from(Value::from(value.expose_secret())) {
                inner.insert(key.clone(), value);
            }
        }
    }
    HashMap::from([(setting.to_owned(), inner)])
}

#[zbus::interface(name = "org.freedesktop.NetworkManager.SecretAgent")]
impl Agent {
    async fn get_secrets(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        connection: Settings,
        connection_path: OwnedObjectPath,
        setting_name: String,
        hints: Vec<String>,
        flags: u32,
    ) -> Result<Settings, AgentError> {
        self.check(&header)?;
        if !bounded(&hints) || setting_name.len() > 64 {
            return Err(AgentError::NoSecrets(
                tr("shell-the-request-is-larger-than-this-agent-accepts").into(),
            ));
        }
        if flags & ALLOW_INTERACTION == 0 {
            return Err(AgentError::NoSecrets(
                tr("shell-the-enzui-agent-keeps-no-secrets").into(),
            ));
        }
        let deadline = tokio::time::Instant::now() + DEADLINE;
        let id = {
            let mut next = lock(&self.next);
            *next += 1;
            *next
        };
        let (tx, mut commands) = mpsc::unbounded_channel();
        {
            let mut pending = lock(&self.pending);
            if pending.len() >= MAX_PENDING {
                return Err(AgentError::NoSecrets(
                    tr("shell-too-many-sign-ins-are-waiting").into(),
                ));
            }
            pending.insert(id, (connection_path.to_string(), setting_name.clone(), tx));
        }
        if setting_name == "vpn"
            && let Some(dialog) =
                auth_dialog(&text(&connection, "vpn", "service-type").unwrap_or_default())
        {
            let answer = vpn_request(
                &dialog,
                &connection,
                flags & REQUEST_NEW != 0,
                &mut commands,
                deadline,
            )
            .await;
            lock(&self.pending).remove(&id);
            return answer;
        }
        let result = async {
            let (kind, message, fields) =
                fields(&connection, &setting_name, &hints).map_err(AgentError::NoSecrets)?;
            if fields.len() > MAX_FIELDS {
                return Err(AgentError::NoSecrets(
                    tr("shell-the-request-asks-for-more-than-this-agent-shows").into(),
                ));
            }
            let name = text(&connection, "connection", "id")
                .unwrap_or_else(|| "network".into())
                .chars()
                .take(80)
                .collect();
            let _ = self.events.send(Event::Ask(Ask {
                id,
                connection: name,
                kind,
                message,
                retry: flags & REQUEST_NEW != 0,
                fields: fields.clone(),
            }));
            let answer = tokio::time::timeout_at(deadline, commands.recv()).await;
            let _ = self.events.send(Event::Done { id });
            match answer {
                Ok(Some(Command::Answer { values, .. })) => {
                    let values: Vec<(String, SecretText)> = values
                        .into_iter()
                        .filter(|(key, value)| {
                            fields.iter().any(|f| &f.key == key)
                                && !value.is_empty()
                                && value.expose_secret().len() <= 4096
                        })
                        .collect();
                    if values.is_empty() {
                        return Err(AgentError::UserCanceled(
                            tr("shell-nothing-was-entered").into(),
                        ));
                    }
                    Ok(reply(&setting_name, &values))
                }
                Ok(Some(Command::Cancel { .. }) | None) => Err(AgentError::UserCanceled(
                    crate::i18n::service_label("shell-the-sign-in-was-cancelled").into(),
                )),
                Err(_) => Err(AgentError::AgentCanceled(
                    crate::i18n::service_label("shell-nobody-answered-in-time").into(),
                )),
            }
        }
        .await;
        lock(&self.pending).remove(&id);
        result
    }
    #[allow(
        clippy::unused_async,
        reason = "This method implements an asynchronous D-Bus interface."
    )]
    async fn cancel_get_secrets(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        connection_path: OwnedObjectPath,
        setting_name: String,
    ) -> Result<(), AgentError> {
        self.check(&header)?;
        let pending = lock(&self.pending);
        for (id, (path, setting, tx)) in pending.iter() {
            if *path == connection_path.as_str() && *setting == setting_name {
                let _ = tx.send(Command::Cancel { id: *id });
            }
        }
        Ok(())
    }
    #[allow(
        clippy::unused_async,
        reason = "This method implements an asynchronous D-Bus interface."
    )]
    async fn save_secrets(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        _connection: Settings,
        _connection_path: OwnedObjectPath,
    ) -> Result<(), AgentError> {
        self.check(&header)
    }
    #[allow(
        clippy::unused_async,
        reason = "This method implements an asynchronous D-Bus interface."
    )]
    async fn delete_secrets(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        _connection: Settings,
        _connection_path: OwnedObjectPath,
    ) -> Result<(), AgentError> {
        self.check(&header)
    }
}

// Accept NetworkManager's unique name only when root owns it.
async fn network_manager(bus: &zbus::fdo::DBusProxy<'_>) -> Option<String> {
    let name = zbus::names::BusName::try_from("org.freedesktop.NetworkManager").ok()?;
    let owner = bus.get_name_owner(name).await.ok()?;
    let uid = bus
        .get_connection_unix_user(owner.clone().into())
        .await
        .ok()?;
    (uid == 0).then(|| owner.to_string())
}

async fn register(system: &zbus::Connection) -> Result<(), String> {
    let manager = zbus::Proxy::new(
        system,
        "org.freedesktop.NetworkManager",
        "/org/freedesktop/NetworkManager/AgentManager",
        "org.freedesktop.NetworkManager.AgentManager",
    )
    .await
    .map_err(|_| tr("shell-networkmanager-is-not-available"))?;
    // Capability 1: VPN hints, so a VPN's own questions reach the dialog.
    manager
        .call::<_, _, ()>("RegisterWithCapabilities", &(IDENTIFIER, 1u32))
        .await
        .map_err(|error| match error {
            zbus::Error::MethodError(_, Some(message), _) => message,
            _ => tr("shell-networkmanager-refused-the-agent").into(),
        })
}

/// Registers with NetworkManager and serves until the command channel closes.
pub async fn run(
    events: mpsc::UnboundedSender<Event>,
    mut commands: mpsc::UnboundedReceiver<Command>,
) -> Result<(), String> {
    let system = zbus::Connection::system()
        .await
        .map_err(|_| tr("shell-no-system-bus"))?;
    let pending: Pending = Arc::default();
    let owner: Owner = Arc::default();
    let agent = Agent {
        events: events.clone(),
        pending: std::sync::Arc::clone(&pending),
        next: Mutex::new(0),
        owner: std::sync::Arc::clone(&owner),
    };
    system
        .object_server()
        .at(AGENT_PATH, agent)
        .await
        .map_err(|_| tr("shell-could-not-publish-the-agent"))?;
    let bus = zbus::fdo::DBusProxy::new(&system)
        .await
        .map_err(|_| tr("shell-no-system-bus"))?;
    // Watch first, so an owner change during registration is not missed.
    let mut owners = bus
        .receive_name_owner_changed_with_args(&[(0, "org.freedesktop.NetworkManager")])
        .await
        .map_err(|_| tr("shell-no-system-bus"))?;
    *lock(&owner) = Some(
        network_manager(&bus)
            .await
            .ok_or_else(|| tr("shell-networkmanager-is-not-running-as-root"))?,
    );
    register(&system).await?;
    use iced::futures::StreamExt;
    const SERVICE: &str = "enzimos-network-secrets-service";
    let update =
        crate::dialog_process::after_update(SERVICE, &system, || lock(&pending).is_empty());
    tokio::pin!(update);
    loop {
        tokio::select! {
            ()=&mut update=>return Ok(()),
            command = commands.recv() => {
                let Some(command) = command else { return Ok(()) };
                let id = match &command {
                    Command::Answer { id, .. } | Command::Cancel { id } => *id,
                };
                if let Some((_, _, tx)) = lock(&pending).get(&id) {
                    let _ = tx.send(command);
                }
            }
            change = owners.next() => {
                let Some(change) = change else { return Err(tr("shell-the-system-bus-closed").into()) };
                withdraw(&owner, &pending);
                if change.args().is_ok_and(|args| args.new_owner().is_some()) {
                    // NetworkManager needs a moment to publish its agent manager.
                    for _ in 0..20 {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                        let Some(name) = network_manager(&bus).await else { continue };
                        *lock(&owner) = Some(name);
                        if register(&system).await.is_ok() {
                            break;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn vpn_withdrawal_and_deadline_reap_the_helper() {
        for cancel in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let script = dir.path().join("prompt");
            let pid = dir.path().join("pid");
            crate::test_files::write_executable(
                &script,
                format!("#!/bin/sh\necho $$ > '{}'\nexec sleep 60\n", pid.display()),
                0o700,
            );
            let (tx, mut rx) = mpsc::unbounded_channel();
            let limit = Duration::from_secs(30);
            let deadline = tokio::time::Instant::now() + limit;
            let connection = Settings::new();
            let request = vpn_request(&script, &connection, false, &mut rx, deadline);
            tokio::pin!(request);
            let started = async {
                while !std::fs::read_to_string(&pid).is_ok_and(|pid| pid.ends_with('\n')) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            };
            tokio::select! {
                answer = &mut request => panic!("ended before the helper started: {answer:?}"),
                () = started => {}
            }
            if cancel {
                tx.send(Command::Cancel { id: 1 }).unwrap();
            } else {
                // Only the clock moves; ending the helper takes real time.
                tokio::time::pause();
                tokio::time::advance(limit).await;
                tokio::time::resume();
            }
            let answer = tokio::time::timeout(limit, request).await.unwrap();
            assert!(matches!(answer, Err(AgentError::AgentCanceled(_))));
            assert_eq!(cancel, tokio::time::Instant::now() < deadline);
            let pid = std::fs::read_to_string(pid).unwrap();
            assert!(!std::path::Path::new(&format!("/proc/{}", pid.trim())).exists());
        }
    }

    #[tokio::test]
    async fn only_a_missing_vpn_helper_is_called_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        for (helper, key) in [
            (
                dir.path().join("missing"),
                "shell-the-vpn-sign-in-program-is-not-installed",
            ),
            (
                dir.path().to_path_buf(),
                "shell-the-vpn-sign-in-program-could-not-be-started",
            ),
        ] {
            let (_tx, mut rx) = mpsc::unbounded_channel();
            let deadline = tokio::time::Instant::now() + DEADLINE;
            let answer = vpn_request(&helper, &Settings::new(), false, &mut rx, deadline).await;
            assert!(matches!(answer, Err(AgentError::NoSecrets(text)) if text == tr(key)));
        }
    }

    fn settings(entries: &[(&str, &str, Value<'_>)]) -> Settings {
        let mut out: Settings = HashMap::new();
        for (setting, key, value) in entries {
            out.entry((*setting).into())
                .or_default()
                .insert((*key).into(), OwnedValue::try_from(value.clone()).unwrap());
        }
        out
    }

    use crate::test_bus::Bus;

    const AGENT_NAME: &str = "dev.enzim.TestSecretAgent";
    type Answer = (Settings,);

    fn wifi_request() -> (Settings, OwnedObjectPath, String, Vec<String>, u32) {
        let connection = settings(&[
            ("connection", "id", Value::from("Home")),
            (
                "802-11-wireless-security",
                "key-mgmt",
                Value::from("wpa-psk"),
            ),
        ]);
        (
            connection,
            OwnedObjectPath::try_from("/org/freedesktop/NetworkManager/Settings/1").unwrap(),
            "802-11-wireless-security".into(),
            Vec::new(),
            ALLOW_INTERACTION,
        )
    }

    async fn ask(
        caller: &zbus::Connection,
        request: (Settings, OwnedObjectPath, String, Vec<String>, u32),
    ) -> Result<Answer, String> {
        caller
            .call_method(
                Some(AGENT_NAME),
                AGENT_PATH,
                Some("org.freedesktop.NetworkManager.SecretAgent"),
                "GetSecrets",
                &request,
            )
            .await
            .map_err(|error| match error {
                zbus::Error::MethodError(name, _, _) => name.to_string(),
                other => other.to_string(),
            })
            .and_then(|reply| {
                reply
                    .body()
                    .deserialize::<Settings>()
                    .map(|s| (s,))
                    .map_err(|e| e.to_string())
            })
    }

    async fn call(
        caller: &zbus::Connection,
        member: &str,
        body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
    ) -> Result<(), String> {
        caller
            .call_method(
                Some(AGENT_NAME),
                AGENT_PATH,
                Some("org.freedesktop.NetworkManager.SecretAgent"),
                member,
                body,
            )
            .await
            .map(drop)
            .map_err(|error| match error {
                zbus::Error::MethodError(name, _, _) => name.to_string(),
                other => other.to_string(),
            })
    }

    async fn agent(
        bus: &Bus,
        owner: Option<String>,
    ) -> (
        zbus::Connection,
        mpsc::UnboundedReceiver<Event>,
        Pending,
        Owner,
    ) {
        let (events, received) = mpsc::unbounded_channel();
        let pending: Pending = Arc::default();
        let trusted: Owner = Arc::new(Mutex::new(owner));
        let served = bus
            .serve(
                AGENT_NAME,
                AGENT_PATH,
                Agent {
                    events,
                    pending: std::sync::Arc::clone(&pending),
                    next: Mutex::new(0),
                    owner: std::sync::Arc::clone(&trusted),
                },
            )
            .await;
        (served, received, pending, trusted)
    }

    #[tokio::test]
    async fn network_secrets_behaviour() {
        {
            {
                let data = HashMap::from([("gateway".to_owned(), "vpn.example.com".to_owned())]);
                assert_eq!(
                    auth_dialog_input(&data),
                    "DATA_KEY=gateway\nDATA_VAL=vpn.example.com\n\nDONE\n\n"
                );
                let answer = "cookie\nabc=1\ngwcert\nsha256:ff\n\n";
                assert_eq!(
                    auth_dialog_output(answer),
                    vec![
                        ("cookie".to_owned(), SecretText::new("abc=1".to_owned())),
                        ("gwcert".to_owned(), SecretText::new("sha256:ff".to_owned()))
                    ]
                );
                assert!(
                    auth_dialog_output("").is_empty(),
                    "a cancelled sign-in answers nothing"
                );
            }
            {
                let data = HashMap::from([
                    ("connection-type".to_owned(), "password-tls".to_owned()),
                    ("username".to_owned(), "ann".to_owned()),
                    ("static-challenge".to_owned(), "Code".to_owned()),
                ]);
                let openvpn = settings(&[
                    ("connection", "id", Value::from("Office")),
                    (
                        "vpn",
                        "service-type",
                        Value::from("org.freedesktop.NetworkManager.openvpn"),
                    ),
                    ("vpn", "data", Value::from(data)),
                ]);
                let (kind, message, asked) = fields(&openvpn, "vpn", &[]).unwrap();
                assert_eq!(kind, Kind::Vpn);
                assert_eq!(
                    message
                        .unwrap()
                        .text()
                        .replace(['\u{2068}', '\u{2069}'], ""),
                    "Signing in as ann"
                );
                assert_eq!(
                    asked.iter().map(|f| f.key.as_str()).collect::<Vec<_>>(),
                    ["password", "challenge-response"]
                );
                let nameless = settings(&[
                    ("connection", "id", Value::from("Hotel")),
                    (
                        "vpn",
                        "service-type",
                        Value::from("org.freedesktop.NetworkManager.openvpn"),
                    ),
                    (
                        "vpn",
                        "data",
                        Value::from(HashMap::from([(
                            "connection-type".to_owned(),
                            "password".to_owned(),
                        )])),
                    ),
                ]);
                let (_, message, _) = fields(
                    &nameless,
                    "vpn",
                    &[
                        "x-vpn-message:A password is required.".into(),
                        "password".into(),
                    ],
                )
                .unwrap();
                assert!(
                    message.unwrap().text().contains("no sign-in name"),
                    "the missing name is the reason, not the password"
                );
                let (_, message, asked) = fields(
                    &openvpn,
                    "vpn",
                    &[
                        "x-vpn-message:Enter your token".into(),
                        "challenge-response".into(),
                    ],
                )
                .unwrap();
                assert_eq!(message.unwrap().text(), "Enter your token");
                assert_eq!(asked.len(), 1);
                for (method, key) in [("tls", "private-key-password"), ("ttls", "password")] {
                    let profile = settings(&[("802-1x", "eap", Value::from(vec![method]))]);
                    assert_eq!(fields(&profile, "802-1x", &[]).unwrap().2[0].key, key);
                }
                let openconnect = settings(&[(
                    "vpn",
                    "service-type",
                    Value::from("org.freedesktop.NetworkManager.openconnect"),
                )]);
                assert!(fields(&openconnect, "vpn", &[]).is_err());
                let wifi = settings(&[(
                    "802-11-wireless-security",
                    "key-mgmt",
                    Value::from("wpa-psk"),
                )]);
                assert_eq!(
                    fields(&wifi, "802-11-wireless-security", &[]).unwrap().2[0].key,
                    "psk"
                );
                let answer = reply(
                    "vpn",
                    &[("password".into(), SecretText::new("s3cret".into()))],
                );
                let secrets = HashMap::<String, String>::try_from(
                    answer["vpn"]["secrets"].try_clone().unwrap(),
                )
                .unwrap();
                assert_eq!(secrets["password"], "s3cret");
            }
        }

        {
            let bus = Bus::start();
            let network_manager = bus.client().await;
            let intruder = bus.client().await;
            let (_agent, mut events, pending, _owner) = agent(
                &bus,
                network_manager
                    .unique_name()
                    .map(std::string::ToString::to_string),
            )
            .await;
            let denied = "org.freedesktop.NetworkManager.SecretAgent.PermissionDenied";
            assert_eq!(ask(&intruder, wifi_request()).await.unwrap_err(), denied);
            assert!(
                events.try_recv().is_err(),
                "a foreign caller opens no dialog"
            );
            let (connection, path, ..) = wifi_request();
            assert_eq!(
                call(
                    &intruder,
                    "SaveSecrets",
                    &(connection.clone(), path.clone())
                )
                .await
                .unwrap_err(),
                denied
            );
            assert_eq!(
                call(
                    &intruder,
                    "DeleteSecrets",
                    &(connection.clone(), path.clone())
                )
                .await
                .unwrap_err(),
                denied
            );
            assert!(
                call(&network_manager, "SaveSecrets", &(connection, path.clone()))
                    .await
                    .is_ok()
            );

            let asking = tokio::spawn({
                let network_manager = network_manager.clone();
                async move { ask(&network_manager, wifi_request()).await }
            });
            let Some(Event::Ask(question)) = events.recv().await else {
                panic!("no dialog")
            };
            assert_eq!(
                (
                    question.connection.as_str(),
                    question.fields[0].key.as_str()
                ),
                ("Home", "psk")
            );
            assert_eq!(
                call(
                    &intruder,
                    "CancelGetSecrets",
                    &(path.clone(), "802-11-wireless-security")
                )
                .await
                .unwrap_err(),
                denied
            );
            assert_eq!(lock(&pending).len(), 1, "still waiting");
            let tx = lock(&pending).get(&question.id).unwrap().2.clone();
            tx.send(Command::Answer {
                id: question.id,
                values: vec![("psk".into(), SecretText::new("hunter22".into()))],
            })
            .unwrap();
            let (answer,) = asking.await.unwrap().unwrap();
            assert_eq!(
                String::try_from(
                    answer["802-11-wireless-security"]["psk"]
                        .try_clone()
                        .unwrap()
                )
                .unwrap(),
                "hunter22"
            );
        }
        {
            let bus = Bus::start();
            let network_manager = bus.client().await;
            let (_agent, mut events, pending, owner) = agent(
                &bus,
                network_manager
                    .unique_name()
                    .map(std::string::ToString::to_string),
            )
            .await;
            let asking = tokio::spawn({
                let network_manager = network_manager.clone();
                async move { ask(&network_manager, wifi_request()).await }
            });
            assert!(matches!(events.recv().await, Some(Event::Ask(_))));
            withdraw(&owner, &pending);
            assert_eq!(
                asking.await.unwrap().unwrap_err(),
                "org.freedesktop.NetworkManager.SecretAgent.UserCanceled"
            );
            assert!(matches!(events.recv().await, Some(Event::Done { .. })));
            assert_eq!(
                ask(&network_manager, wifi_request()).await.unwrap_err(),
                "org.freedesktop.NetworkManager.SecretAgent.PermissionDenied"
            );
        }
        {
            let bus = Bus::start();
            let network_manager = bus.client().await;
            let (_agent, mut events, _pending, _owner) = agent(
                &bus,
                network_manager
                    .unique_name()
                    .map(std::string::ToString::to_string),
            )
            .await;
            let no_secrets = "org.freedesktop.NetworkManager.SecretAgent.NoSecrets";
            let mut request = wifi_request();
            request.3 = vec!["x".repeat(MAX_HINT_BYTES + 1)];
            assert_eq!(
                ask(&network_manager, request).await.unwrap_err(),
                no_secrets
            );
            let mut request = wifi_request();
            request.3 = (0..=MAX_HINTS).map(|i| format!("x-{i}")).collect();
            assert_eq!(
                ask(&network_manager, request).await.unwrap_err(),
                no_secrets
            );
            let mut request = wifi_request();
            request.2 = "vpn".into();
            request.3 = (0..=MAX_FIELDS).map(|i| format!("secret{i}")).collect();
            assert_eq!(
                ask(&network_manager, request).await.unwrap_err(),
                no_secrets
            );
            assert!(
                events.try_recv().is_err(),
                "nothing oversized reached the dialog"
            );
            let mut waiting = Vec::new();
            for _ in 0..MAX_PENDING {
                let network_manager = network_manager.clone();
                waiting.push(tokio::spawn(async move {
                    ask(&network_manager, wifi_request()).await
                }));
                assert!(matches!(events.recv().await, Some(Event::Ask(_))));
            }
            assert_eq!(
                ask(&network_manager, wifi_request()).await.unwrap_err(),
                no_secrets
            );
            for task in waiting {
                task.abort();
            }
        }
    }
}
