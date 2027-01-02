//! Session polkit agent relaying PAM prompts through polkit's helper.
//! The helper authenticates with polkitd; this client only relays questions and answers.

use enzimos_shell::i18n::tr;
use enzui_security::secret::SecretText;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;
use zbus::zvariant::{OwnedValue, Value};

const AGENT_PATH: &str = "/dev/enzim/PolicyKit1/AuthenticationAgent";
const AUTHORITY: &str = "org.freedesktop.PolicyKit1";
const REREGISTER_DELAY: std::time::Duration = std::time::Duration::from_millis(500);
const REREGISTER_ATTEMPTS: u32 = 5;
const HELPER_SOCKET: &str = "/run/polkit/agent-helper.socket";
const HELPERS: [&str; 2] = [
    "/usr/lib/polkit-1/polkit-agent-helper-1",
    "/usr/libexec/polkit-agent-helper-1",
];

/// Someone who may authenticate the request.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub uid: u32,
    pub name: String,
    pub display: String,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AuthRequest {
    pub id: u64,
    pub action: String,
    pub message: String,
    pub identities: Vec<Identity>,
    /// The identity asked first: the session's user when allowed.
    pub preferred: u32,
    /// Older services reject an unknown reply opcode during a rolling update.
    #[serde(default)]
    pub supports_scan: bool,
    /// This account's fingerprint is expected to work here; the reader may still be starting.
    #[serde(default)]
    pub fingerprint: bool,
}

/// Whether an action may be approved with a fingerprint. Changes to fingerprints and
/// accounts always need the password.
pub fn scan_allowed(action: &str) -> bool {
    ![
        "net.reactivated.fprint.",
        "dev.enzim.Fingerprint",
        "org.freedesktop.accounts.",
    ]
    .iter()
    .any(|prefix| action.starts_with(prefix))
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Begin(AuthRequest),
    Fingerprint {
        id: u64,
        hint: Option<String>,
    },
    Retry {
        id: u64,
    },
    /// PAM asks a question; `secret` hides the typing.
    Prompt {
        id: u64,
        text: String,
        secret: bool,
    },
    /// A message from PAM or from the agent (`error` for failures).
    Notice {
        id: u64,
        text: String,
        error: bool,
    },
    /// The request ended: authenticated, cancelled or given up.
    Done {
        id: u64,
    },
    /// The agent could not register; nothing will be asked.
    Unavailable(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Scan {
        id: u64,
    },
    Answer {
        id: u64,
        text: SecretText,
    },
    /// Authenticate as someone else from the request's identities.
    Identity {
        id: u64,
        uid: u32,
    },
    Cancel {
        id: u64,
    },
}

use crate::dialog_process::{Prompt, Reply, Route};
impl Prompt for Event {
    type Command = Command;
    const BINARY: &'static str = "enzimos-polkit-agent";
    fn route(&self) -> Route {
        match self {
            Self::Begin(request) => Route::Start(request.id),
            Self::Fingerprint { id, .. }
            | Self::Retry { id }
            | Self::Prompt { id, .. }
            | Self::Notice { id, .. } => Route::Update(*id),
            Self::Done { id } => Route::End(*id),
            Self::Unavailable(_) => Route::Unavailable,
        }
    }
    fn command(id: u64, reply: Reply) -> Command {
        match reply {
            Reply::Scan => Command::Scan { id },
            Reply::Answer(text) => Command::Answer { id, text },
            Reply::Identity(uid) => Command::Identity { id, uid },
            _ => Command::Cancel { id },
        }
    }
    fn reply(command: Command) -> Reply {
        match command {
            Command::Scan { .. } => Reply::Scan,
            Command::Answer { text, .. } => Reply::Answer(text),
            Command::Identity { uid, .. } => Reply::Identity(uid),
            Command::Cancel { .. } => Reply::Cancel,
        }
    }
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.PolicyKit1.Error")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Cancelled(String),
    Failed(String),
}

type Pending = Arc<Mutex<BTreeMap<u64, (String, mpsc::UnboundedSender<Command>)>>>;

struct Agent {
    events: mpsc::UnboundedSender<Event>,
    pending: Pending,
    next: Mutex<u64>,
}

fn passwd() -> Vec<(String, u32, u32, String)> {
    std::fs::read_to_string("/etc/passwd")
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split(':').collect();
            let [name, _, uid, gid, gecos, ..] = f.as_slice() else {
                return None;
            };
            Some((
                (*name).to_owned(),
                uid.parse().ok()?,
                gid.parse().ok()?,
                gecos.split(',').next().unwrap_or("").trim().to_owned(),
            ))
        })
        .collect()
}

/// The users behind polkit's identities; groups (like `wheel`) expand to
/// their members, the way other agents present them.
pub fn identities(
    raw: &[(String, HashMap<String, OwnedValue>)],
    passwd: &[(String, u32, u32, String)],
    group: &str,
) -> Vec<Identity> {
    let person = |uid: u32| {
        passwd
            .iter()
            .find(|p| p.1 == uid)
            .map(|(name, uid, _, real)| Identity {
                uid: *uid,
                name: name.clone(),
                display: if real.is_empty() {
                    name.clone()
                } else {
                    real.clone()
                },
            })
    };
    let mut out: Vec<Identity> = Vec::new();
    for (kind, fields) in raw {
        let number = |key: &str| fields.get(key).and_then(|v| u32::try_from(v).ok());
        let found: Vec<Identity> = match kind.as_str() {
            "unix-user" => number("uid").and_then(person).into_iter().collect(),
            "unix-group" => {
                let Some(gid) = number("gid") else { continue };
                let members: Vec<&str> = group
                    .lines()
                    .find(|l| l.split(':').nth(2).and_then(|g| g.parse::<u32>().ok()) == Some(gid))
                    .and_then(|l| l.split(':').nth(3))
                    .map(|m| m.split(',').filter(|m| !m.is_empty()).collect())
                    .unwrap_or_default();
                passwd
                    .iter()
                    .filter(|p| p.2 == gid || members.contains(&p.0.as_str()))
                    .filter_map(|p| person(p.1))
                    .collect()
            }
            _ => Vec::new(),
        };
        for identity in found {
            if !out.iter().any(|o| o.uid == identity.uid) && out.len() < 16 {
                out.push(identity);
            }
        }
    }
    out
}

enum Outcome {
    Success,
    Failed,
    Cancelled,
    Switch(u32),
    Broken(String),
}

async fn helper(
    user: &str,
    cookie: &str,
) -> Result<
    (
        Box<dyn tokio::io::AsyncRead + Unpin + Send>,
        Box<dyn AsyncWrite + Unpin + Send>,
        Option<tokio::process::Child>,
    ),
    String,
> {
    if let Ok(stream) = tokio::net::UnixStream::connect(HELPER_SOCKET).await {
        let (read, mut write) = stream.into_split();
        write
            .write_all(format!("{user}\n{cookie}\n").as_bytes())
            .await
            .map_err(|_| tr("shell-the-polkit-helper-stopped-answering"))?;
        return Ok((Box::new(read), Box::new(write), None));
    }
    let path = HELPERS
        .iter()
        .find(|p| std::path::Path::new(p).exists())
        .ok_or_else(|| tr("shell-polkit-s-authentication-helper-is-not-installed"))?;
    let mut child = tokio::process::Command::new(path)
        .arg(user)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| tr("shell-polkit-s-authentication-helper-could-not-start"))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| tr("shell-polkit-s-authentication-helper-could-not-start"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| tr("shell-polkit-s-authentication-helper-could-not-start"))?;
    stdin
        .write_all(format!("{cookie}\n").as_bytes())
        .await
        .map_err(|_| tr("shell-the-polkit-helper-stopped-answering"))?;
    Ok((Box::new(stdout), Box::new(stdin), Some(child)))
}

const MAX_LINE: u64 = 8192;
const MACHINE: std::time::Duration = std::time::Duration::from_secs(10);

fn unavailable() -> Outcome {
    Outcome::Broken(tr("shell-the-polkit-helper-stopped-answering").into())
}

// A queued answer must never be treated as consent to a future prompt.
// Cancellation wins even when a success reply is ready in the same poll.
async fn machine<T>(
    work: impl std::future::Future<Output = T>,
    commands: &mut mpsc::UnboundedReceiver<Command>,
) -> Result<T, Outcome> {
    let timeout = tokio::time::sleep(MACHINE);
    tokio::pin!(work, timeout);
    loop {
        tokio::select! {
            biased;
            () = &mut timeout => return Err(unavailable()),
            command = commands.recv() => match command {
                Some(Command::Identity { uid, .. }) => return Err(Outcome::Switch(uid)),
                Some(Command::Answer { .. } | Command::Scan { .. }) => continue,
                _ => return Err(Outcome::Cancelled),
            },
            result = &mut work => return Ok(result),
        }
    }
}

// The backend exports a session object before enabling remote input. Treat
// even a pending session as shared, without starting an absent backend.
async fn private_desktop(bus: &zbus::Connection) -> zbus::Result<bool> {
    const NAME: &str = "org.freedesktop.impl.portal.desktop.enzuiremote";
    let uid = rustix::process::geteuid().as_raw();
    for path in [
        format!("/run/enzimos-remote/sharing/{uid}/grant.json"),
        format!("/run/enzimos-compositor-grants/enzimos-desktop-sharing@{uid}.grant"),
    ] {
        if std::fs::exists(path).unwrap_or(true) {
            return Ok(false);
        }
    }
    let dbus = zbus::fdo::DBusProxy::new(bus).await?;
    if !dbus.name_has_owner(NAME.try_into()?).await? {
        return Ok(true);
    }
    let proxy = zbus::fdo::IntrospectableProxy::builder(bus)
        .destination(NAME)?
        .path("/org/freedesktop/portal/desktop")?
        .build()
        .await?;
    let xml = proxy.introspect().await?;
    Ok(!xml.contains("<node name=\"session\"") && !xml.contains("<node name='session'"))
}

static SCAN_DISABLED: AtomicBool = AtomicBool::new(false);
/// The reader's last answer. Opting in takes an enrolled finger, so it starts as a yes.
static READER_READY: AtomicBool = AtomicBool::new(true);
const PRIVATE_QUERY: std::time::Duration = std::time::Duration::from_millis(120);

/// Whether the account chose the reader and nothing shares the desktop.
async fn scan_offered() -> bool {
    let private = async {
        let bus = zbus::Connection::session().await?;
        private_desktop(&bus).await
    };
    !SCAN_DISABLED.load(Ordering::Relaxed)
        && crate::fingerprint::approval_chosen().await
        && matches!(
            tokio::time::timeout(PRIVATE_QUERY, private).await,
            Ok(Ok(true))
        )
}

async fn guarded_scan(
    user: &str,
    cookie: &str,
    id: u64,
    events: &mpsc::UnboundedSender<Event>,
) -> Option<BufReader<tokio::net::UnixStream>> {
    use crate::session_activity::{self, State};
    use iced::futures::StreamExt;
    let mut activity = Box::pin(session_activity::scan_activity());
    let bus = zbus::Connection::session().await.ok()?;
    if activity.next().await != Some(State::Active) || !private_desktop(&bus).await.ok()? {
        return None;
    }
    let watch = async {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            if !private_desktop(&bus).await.unwrap_or(false) {
                break;
            }
        }
    };
    tokio::select! {
        biased;
        _ = activity.next() => None,
        () = watch => None,
        reader = async {
            let reader = scan(user, cookie, id, events).await.ok()?;
            private_desktop(&bus).await.ok()?.then_some(reader)
        } => reader,
    }
}

async fn scan(
    user: &str,
    cookie: &str,
    id: u64,
    events: &mpsc::UnboundedSender<Event>,
) -> std::io::Result<BufReader<tokio::net::UnixStream>> {
    use crate::fingerprint::{Approval, Scan, approval, guidance};
    use rustix::net::{self, AddressFamily, SocketAddrUnix, SocketFlags, SocketType};
    use tokio::io::AsyncReadExt;

    if SCAN_DISABLED.load(Ordering::Relaxed) || approval().await != Approval::Enabled {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    let socket = net::socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        None,
    )?;
    let tag = format!("enzimos-fingerprint-{}-{id}", std::process::id());
    net::bind(&socket, &SocketAddrUnix::new_abstract_name(tag.as_bytes())?)?;
    net::connect(&socket, &SocketAddrUnix::new(HELPER_SOCKET)?)?;
    if !net::sockopt::socket_peercred(&socket)?.uid.is_root() {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    let mut stream = tokio::net::UnixStream::from_std(socket.into())?;
    stream
        .write_all(format!("{user}\n{cookie}\n").as_bytes())
        .await?;
    let mut reader = BufReader::new(stream);
    let mut hello = String::new();
    (&mut reader).take(MAX_LINE).read_line(&mut hello).await?;
    if hello.trim_end() != "PAM_TEXT_INFO enzimos-fingerprint-gate" {
        SCAN_DISABLED.store(true, Ordering::Relaxed);
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    for _ in 0..32 {
        let mut line = String::new();
        (&mut reader).take(MAX_LINE).read_line(&mut line).await?;
        if !line.ends_with('\n') {
            break;
        }
        let line = line.trim_end();
        if line == "PAM_PROMPT_ECHO_ON enzimos-confirm-fingerprint" {
            return Ok(reader);
        } else if let Some(text) = line
            .strip_prefix("PAM_TEXT_INFO ")
            .or_else(|| line.strip_prefix("PAM_ERROR_MSG "))
        {
            let _ = events.send(Event::Fingerprint {
                id,
                hint: Some(match guidance(text) {
                    (Scan::Prompt, _) if !text.contains("wip") => {
                        tr("shell-fingerprint-approval-touch").into()
                    }
                    (_, hint) => hint,
                }),
            });
        } else {
            break;
        }
    }
    Err(std::io::ErrorKind::PermissionDenied.into())
}

async fn converse(
    user: &str,
    cookie: &str,
    id: u64,
    events: &mpsc::UnboundedSender<Event>,
    commands: &mut mpsc::UnboundedReceiver<Command>,
) -> Outcome {
    // Dropping a pending pam_unix prompt can record a failure in pam_faillock.
    // Start the password transaction only when it has a password to check.
    let submitted = if crate::fingerprint::approval_supported() {
        if events
            .send(Event::Prompt {
                id,
                text: String::new(),
                secret: true,
            })
            .is_err()
        {
            return Outcome::Cancelled;
        }
        let mut scanning = false;
        let mut started = false;
        let attempt = async {
            tokio::time::timeout(
                std::time::Duration::from_secs(22),
                guarded_scan(user, cookie, id, events),
            )
            .await
        };
        tokio::pin!(attempt);
        loop {
            tokio::select! {
                biased;
                command = commands.recv() => match command {
                    Some(Command::Answer { text, .. }) => {
                        if scanning {
                            let _ = events.send(Event::Fingerprint { id, hint: None });
                        }
                        break Some(text);
                    }
                    Some(Command::Identity { uid, .. }) => return Outcome::Switch(uid),
                    Some(Command::Scan { .. }) => {
                        if !started {
                            started = true;
                            scanning = true;
                        }
                    }
                    _ => return Outcome::Cancelled,
                },
                result = &mut attempt, if scanning => {
                    if let Ok(Some(mut reader)) = result {
                        // Once released, this helper alone owns the cookie.
                        let finish = async {
                            use tokio::io::AsyncReadExt;
                            reader.get_mut().write_all(b"continue\n").await?;
                            let mut line = String::new();
                            reader.take(MAX_LINE).read_line(&mut line).await?;
                            Ok::<_, std::io::Error>(line == "SUCCESS\n")
                        };
                        return if matches!(tokio::time::timeout(MACHINE, finish).await, Ok(Ok(true))) {
                            Outcome::Success
                        } else {
                            unavailable()
                        };
                    }
                    scanning = false;
                    let _ = events.send(Event::Fingerprint { id, hint: None });
                }
            }
        }
    } else {
        None
    };
    let (read, write, _child) = match machine(helper(user, cookie), commands).await {
        Ok(Ok(parts)) => parts,
        Ok(Err(error)) => return Outcome::Broken(error),
        Err(outcome) => return outcome,
    };
    exchange(read, write, id, events, commands, submitted).await
}

async fn exchange(
    read: impl tokio::io::AsyncRead + Unpin,
    mut write: impl AsyncWrite + Unpin,
    id: u64,
    events: &mpsc::UnboundedSender<Event>,
    commands: &mut mpsc::UnboundedReceiver<Command>,
    mut submitted: Option<SecretText>,
) -> Outcome {
    use tokio::io::AsyncReadExt;
    let mut reader = BufReader::new(read);
    let mut answered = false;
    for _ in 0..32 {
        let mut line = String::new();
        let mut limited = (&mut reader).take(MAX_LINE);
        match machine(limited.read_line(&mut line), commands).await {
            Err(outcome) => return outcome,
            Ok(Ok(_)) if line.ends_with('\n') => {}
            _ => return unavailable(),
        }
        let line = line.trim_end();
        let (secret, question) = if let Some(text) = line.strip_prefix("PAM_PROMPT_ECHO_OFF ") {
            (true, Some(text))
        } else if let Some(text) = line.strip_prefix("PAM_PROMPT_ECHO_ON ") {
            (false, Some(text))
        } else {
            (false, None)
        };
        if let Some(text) = question {
            let answer = if let Some(password) = submitted.take()
                && secret
                && text
                    .trim()
                    .trim_end_matches(':')
                    .eq_ignore_ascii_case("password")
            {
                password
            } else {
                let question = (text.trim().chars().take(200).collect::<String>(), secret);
                if events
                    .send(Event::Prompt {
                        id,
                        text: question.0,
                        secret,
                    })
                    .is_err()
                {
                    return Outcome::Cancelled;
                }
                // Human think time is independent of the protocol deadlines.
                loop {
                    match commands.recv().await {
                        Some(Command::Answer { text, .. }) => break text,
                        Some(Command::Identity { uid, .. }) => return Outcome::Switch(uid),
                        Some(Command::Scan { .. }) => continue,
                        _ => return Outcome::Cancelled,
                    }
                }
            };
            // The helper reads one line per answer.
            let line = SecretText::new(
                answer
                    .expose_secret()
                    .chars()
                    .filter(|c| *c != '\n' && *c != '\r')
                    .chain(['\n'])
                    .collect(),
            );
            match machine(write.write_all(line.expose_secret().as_bytes()), commands).await {
                Ok(Ok(())) => answered = true,
                Ok(Err(_)) => return unavailable(),
                Err(outcome) => return outcome,
            }
            continue;
        }
        if let Some(text) = line.strip_prefix("PAM_ERROR_MSG ") {
            let _ = events.send(Event::Notice {
                id,
                text: text.trim().chars().take(200).collect(),
                error: true,
            });
        } else if let Some(text) = line.strip_prefix("PAM_TEXT_INFO ") {
            let _ = events.send(Event::Notice {
                id,
                text: text.trim().chars().take(200).collect(),
                error: false,
            });
        } else if line == "SUCCESS" {
            return Outcome::Success;
        } else if line == "FAILURE" {
            return if answered {
                Outcome::Failed
            } else {
                unavailable()
            };
        } else {
            return unavailable();
        }
    }
    unavailable()
}

// Only the current polkit authority may start or cancel a conversation.
async fn from_authority(header: &zbus::message::Header<'_>, connection: &zbus::Connection) -> bool {
    let Some(sender) = header.sender() else {
        return false;
    };
    let Ok(bus) = zbus::fdo::DBusProxy::new(connection).await else {
        return false;
    };
    let Ok(authority) = zbus::names::BusName::try_from(AUTHORITY) else {
        return false;
    };
    bus.get_name_owner(authority)
        .await
        .is_ok_and(|owner| owner.as_str() == sender.as_str())
}

#[zbus::interface(name = "org.freedesktop.PolicyKit1.AuthenticationAgent")]
impl Agent {
    #[allow(
        clippy::too_many_arguments,
        reason = "The D-Bus method signature fixes the arguments."
    )]
    async fn begin_authentication(
        &self,
        action_id: String,
        message: String,
        _icon_name: String,
        _details: HashMap<String, String>,
        cookie: String,
        identities: Vec<(String, HashMap<String, OwnedValue>)>,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<(), AgentError> {
        if !from_authority(&header, connection).await {
            return Err(AgentError::Failed(
                "Only the polkit authority may begin authentication".into(),
            ));
        }
        let people = identities_now(&identities);
        if people.is_empty() {
            return Err(AgentError::Failed(
                tr("shell-no-one-can-authenticate-this-request").into(),
            ));
        }
        let id = {
            let mut next = self
                .next
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *next += 1;
            *next
        };
        let own = rustix::process::getuid().as_raw();
        let mut uid = people
            .iter()
            .find(|p| p.uid == own)
            .unwrap_or(&people[0])
            .uid;
        let (tx, mut commands) = mpsc::unbounded_channel();
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id, (cookie.clone(), tx));
        let offered =
            people.iter().any(|p| p.uid == own) && scan_allowed(&action_id) && scan_offered().await;
        let _ = self.events.send(Event::Begin(AuthRequest {
            id,
            action: action_id.chars().take(128).collect(),
            message: message.chars().take(400).collect(),
            identities: people.clone(),
            preferred: uid,
            supports_scan: true,
            fingerprint: offered && READER_READY.load(Ordering::Relaxed),
        }));
        if offered {
            let events = self.events.clone();
            tokio::spawn(async move {
                let ready = crate::fingerprint::has_enrolled().await;
                READER_READY.store(ready, Ordering::Relaxed);
                if !ready {
                    let _ = events.send(Event::Fingerprint { id, hint: None });
                }
            });
        }
        let mut failures = 0;
        let mut delay = false;
        let result = loop {
            let Some(user) = people.iter().find(|p| p.uid == uid).map(|p| p.name.clone()) else {
                break Err(AgentError::Failed(tr("shell-unknown-identity").into()));
            };
            if failures >= 3 {
                break Err(AgentError::Failed(
                    crate::i18n::service_label("shell-authentication-was-cancelled").into(),
                ));
            }
            if std::mem::take(&mut delay)
                && let Err(outcome) = machine(
                    tokio::time::sleep(std::time::Duration::from_millis(750)),
                    &mut commands,
                )
                .await
            {
                if let Outcome::Switch(next) = outcome {
                    uid = next;
                    continue;
                }
                break Err(AgentError::Cancelled(
                    crate::i18n::service_label("shell-authentication-was-cancelled").into(),
                ));
            }

            match converse(&user, &cookie, id, &self.events, &mut commands).await {
                Outcome::Success => break Ok(()),
                Outcome::Failed => {
                    failures += 1;
                    delay = true;
                    let _ = self.events.send(Event::Retry { id });
                }
                Outcome::Switch(next) if people.iter().any(|p| p.uid == next) => {
                    uid = next;
                }
                Outcome::Switch(_) => {}
                Outcome::Cancelled => {
                    break Err(AgentError::Cancelled(
                        crate::i18n::service_label("shell-authentication-was-cancelled").into(),
                    ));
                }
                Outcome::Broken(error) => break Err(AgentError::Failed(error)),
            }
        };
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&id);
        let _ = self.events.send(Event::Done { id });
        if result.is_ok() && uid == own && !action_id.starts_with("net.reactivated.fprint.") {
            tokio::spawn(crate::fingerprint::offer_approval());
        }
        result
    }
    async fn cancel_authentication(
        &self,
        cookie: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) {
        if !from_authority(&header, connection).await {
            return;
        }
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (id, (known, tx)) in pending.iter() {
            if *known == cookie {
                let _ = tx.send(Command::Cancel { id: *id });
            }
        }
    }
}

fn identities_now(raw: &[(String, HashMap<String, OwnedValue>)]) -> Vec<Identity> {
    identities(
        raw,
        &passwd(),
        &std::fs::read_to_string("/etc/group").unwrap_or_default(),
    )
}

async fn session_id(system: &zbus::Connection) -> Result<String, String> {
    if let Ok(id) = std::env::var("XDG_SESSION_ID")
        && !id.is_empty()
        && id.len() <= 64
    {
        return Ok(id);
    }
    let manager = zbus::Proxy::new(
        system,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await
    .map_err(|_| tr("shell-logind-is-not-available"))?;
    let path: zbus::zvariant::OwnedObjectPath = manager
        .call("GetSessionByPID", &(std::process::id()))
        .await
        .map_err(|_| tr("shell-this-process-is-not-in-a-login-session"))?;
    let session = zbus::Proxy::new(
        system,
        "org.freedesktop.login1",
        path,
        "org.freedesktop.login1.Session",
    )
    .await
    .map_err(|_| tr("shell-logind-is-not-available"))?;
    session
        .get_property::<String>("Id")
        .await
        .map_err(|_| tr("shell-logind-is-not-available").into())
}

async fn register(system: &zbus::Connection, session: &str) -> Result<(), String> {
    let subject: (&str, HashMap<&str, Value>) = (
        "unix-session",
        HashMap::from([("session-id", Value::from(session))]),
    );
    let locale = std::env::var("LANG").unwrap_or_else(|_| "C.UTF-8".into());
    system
        .call_method(
            Some(AUTHORITY),
            "/org/freedesktop/PolicyKit1/Authority",
            Some("org.freedesktop.PolicyKit1.Authority"),
            "RegisterAuthenticationAgent",
            &(subject, locale.as_str(), AGENT_PATH),
        )
        .await
        .map(drop)
        .map_err(|error| match error {
            zbus::Error::MethodError(_, Some(message), _) => message,
            _ => tr("shell-polkit-refused-the-agent").into(),
        })
}

async fn register_with_retries(system: &zbus::Connection, session: &str) {
    for attempt in 1..=REREGISTER_ATTEMPTS {
        match register(system, session).await {
            Ok(()) => return,
            Err(error) if attempt == REREGISTER_ATTEMPTS => {
                eprintln!("enzimos-polkit-agent: {error}");
            }
            Err(_) => tokio::time::sleep(REREGISTER_DELAY * attempt).await,
        }
    }
}

/// Registers the agent for this login session and serves it until the
/// command channel closes, registering again whenever polkitd restarts.
pub async fn run(
    events: mpsc::UnboundedSender<Event>,
    commands: mpsc::UnboundedReceiver<Command>,
) -> Result<(), String> {
    let system = zbus::Connection::system()
        .await
        .map_err(|_| tr("shell-no-system-bus"))?;
    let session = session_id(&system).await?;
    serve(&system, &session, events, commands).await
}

async fn serve(
    system: &zbus::Connection,
    session: &str,
    events: mpsc::UnboundedSender<Event>,
    mut commands: mpsc::UnboundedReceiver<Command>,
) -> Result<(), String> {
    use iced::futures::StreamExt;

    let pending: Pending = Arc::default();
    let agent = Agent {
        events,
        pending: std::sync::Arc::clone(&pending),
        next: Mutex::new(0),
    };
    system
        .object_server()
        .at(AGENT_PATH, agent)
        .await
        .map_err(|_| tr("shell-could-not-publish-the-agent"))?;
    let bus = zbus::fdo::DBusProxy::new(system)
        .await
        .map_err(|_| tr("shell-polkit-is-not-available"))?;
    let mut owners = bus
        .receive_name_owner_changed_with_args(&[(0, AUTHORITY)])
        .await
        .map_err(|_| tr("shell-polkit-is-not-available"))?;
    register(system, session).await?;
    const SERVICE: &str = "enzimos-polkit-agent-service";
    let update = crate::dialog_process::after_update(SERVICE, system, || {
        pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    });
    tokio::pin!(update);
    loop {
        tokio::select! {
            ()=&mut update=>return Ok(()),
            command = commands.recv() => {
                let Some(command) = command else { break };
                let id = match &command {
                    Command::Scan { id } | Command::Answer { id, .. }
                    | Command::Identity { id, .. }
                    | Command::Cancel { id } => *id,
                };
                if let Some((_, tx)) = pending
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(&id)
                {
                    let _ = tx.send(command);
                }
            }
            Some(change) = owners.next() => {
                // polkitd keeps agent registrations in memory, so a new owner
                // of the authority name has none.
                if change.args().is_ok_and(|args| args.new_owner().is_some()) {
                    register_with_retries(system, session).await;
                } else {
                    // A stopped polkitd is bus-activated; starting it here lets
                    // the agent register before the next authorization check.
                    tokio::time::sleep(REREGISTER_DELAY).await;
                    let authority =
                        zbus::names::WellKnownName::from_static_str_unchecked(AUTHORITY);
                    let _ = bus.start_service_by_name(authority, 0).await;
                }
            }
        }
    }
    Ok(())
}

/// Exits with the parent shell to prevent duplicate session agents.
pub fn exit_with_parent() {
    use rustix::{
        event::{PollFd, PollFlags, poll},
        io::Errno,
        process::{Pid, PidfdFlags, pidfd_open},
    };

    let parent = std::os::unix::process::parent_id();
    let descriptor = Pid::from_raw(parent.cast_signed())
        .and_then(|pid| pidfd_open(pid, PidfdFlags::empty()).ok());
    if std::os::unix::process::parent_id() != parent {
        std::process::exit(0);
    }
    std::thread::spawn(move || {
        if let Some(descriptor) = descriptor {
            let mut fds = [PollFd::new(&descriptor, PollFlags::IN)];
            loop {
                match poll(&mut fds, None) {
                    Ok(_) => std::process::exit(0),
                    Err(Errno::INTR) => (),
                    Err(_) => break,
                }
            }
        }
        while std::os::unix::process::parent_id() == parent {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        std::process::exit(0);
    });
}

pub fn supervise(binary: std::path::PathBuf) {
    supervise_when(binary, None);
}

pub fn supervise_when(binary: std::path::PathBuf, demand: Option<fn()>) {
    std::thread::spawn(move || {
        let mut failures = 0u32;
        loop {
            if let Some(wait) = demand {
                wait();
            }
            let started = std::time::Instant::now();
            use std::os::unix::process::CommandExt;
            let status = if crate::native_helper::available(&binary) {
                std::process::Command::new(&binary)
                    .env(crate::native_helper::CHILD_ROLE, "session")
                    .process_group(0)
                    .stdin(std::process::Stdio::null())
                    .spawn()
                    .and_then(|mut child| {
                        let _group = crate::native_helper::StartupGroup::new(Some(child.id()));
                        child.wait()
                    })
            } else {
                Err(std::io::Error::other("native helper is unavailable"))
            };
            match status {
                Ok(status) if demand.is_some() && status.success() => {
                    failures = 0;
                    continue;
                }
                Ok(status) => eprintln!("enzimos-shell: {} exited with {status}", binary.display()),
                Err(error) => {
                    eprintln!("enzimos-shell: {}: {error}", binary.display());
                    if demand.is_none() {
                        return;
                    }
                }
            }
            failures = if started.elapsed() > std::time::Duration::from_secs(60) {
                1
            } else {
                (failures + 1).min(5)
            };
            if demand.is_none() && failures >= 5 {
                eprintln!(
                    "enzimos-shell: {} keeps exiting; giving up",
                    binary.display()
                );
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(2 * u64::from(failures)));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn protocol_loss_and_late_success_deny() {
        let (events, mut shown) = mpsc::unbounded_channel();
        let (tx, mut commands) = mpsc::unbounded_channel();
        for bytes in [b"".as_slice(), b"FAILURE\n", b"SUCCESS", &vec![b'a'; 8193]] {
            assert!(matches!(
                exchange(bytes, tokio::io::sink(), 1, &events, &mut commands, None).await,
                Outcome::Broken(_)
            ));
        }
        tx.send(Command::Cancel { id: 1 }).unwrap();
        assert!(matches!(
            exchange(
                b"SUCCESS\n".as_slice(),
                tokio::io::sink(),
                1,
                &events,
                &mut commands,
                None
            )
            .await,
            Outcome::Cancelled
        ));
        let (writer, _silent) = tokio::io::duplex(1);
        let work = exchange(
            b"PAM_PROMPT_ECHO_OFF password\nSUCCESS\n".as_slice(),
            writer,
            1,
            &events,
            &mut commands,
            None,
        );
        let input = async {
            assert!(matches!(shown.recv().await, Some(Event::Prompt { .. })));
            tx.send(Command::Answer {
                id: 1,
                text: SecretText::new("example".to_owned()),
            })
            .unwrap();
        };
        let (outcome, ()) = tokio::join!(work, input);
        assert!(matches!(outcome, Outcome::Broken(_)));
    }

    #[tokio::test]
    async fn only_the_polkit_authority_begins_or_cancels_authentication() {
        let bus = crate::test_bus::Bus::start();
        let (events, mut shown) = mpsc::unbounded_channel();
        let pending: Pending = Arc::default();
        let agent_name = "dev.enzim.TestPolkitAgent";
        let _agent = bus
            .serve(
                agent_name,
                AGENT_PATH,
                Agent {
                    events,
                    pending: Arc::clone(&pending),
                    next: Mutex::new(0),
                },
            )
            .await;
        let authority = bus.client().await;
        authority.request_name(AUTHORITY).await.unwrap();
        let intruder = bus.client().await;
        // Empty identities stop an admitted request before any helper starts.
        let begin = async |caller: &zbus::Connection| {
            let identities: Vec<(String, HashMap<String, OwnedValue>)> = Vec::new();
            match caller
                .call_method(
                    Some(agent_name),
                    AGENT_PATH,
                    Some("org.freedesktop.PolicyKit1.AuthenticationAgent"),
                    "BeginAuthentication",
                    &(
                        "org.example.action",
                        "message",
                        "",
                        HashMap::<String, String>::new(),
                        "cookie",
                        identities,
                    ),
                )
                .await
            {
                Err(zbus::Error::MethodError(_, Some(message), _)) => message,
                other => panic!("unexpected reply {other:?}"),
            }
        };
        assert_eq!(
            begin(&intruder).await,
            "Only the polkit authority may begin authentication"
        );
        assert_eq!(
            begin(&authority).await,
            tr("shell-no-one-can-authenticate-this-request")
        );

        let (tx, mut commands) = mpsc::unbounded_channel();
        pending.lock().unwrap().insert(7, ("cookie".into(), tx));
        let cancel = async |caller: &zbus::Connection| {
            caller
                .call_method(
                    Some(agent_name),
                    AGENT_PATH,
                    Some("org.freedesktop.PolicyKit1.AuthenticationAgent"),
                    "CancelAuthentication",
                    &("cookie",),
                )
                .await
                .unwrap();
        };
        cancel(&intruder).await;
        assert!(commands.try_recv().is_err());
        cancel(&authority).await;
        assert_eq!(commands.try_recv().unwrap(), Command::Cancel { id: 7 });
        assert!(shown.try_recv().is_err(), "no dialog opened");
    }

    #[derive(Clone, Default)]
    struct Authority {
        registrations: Arc<Mutex<Vec<String>>>,
    }

    #[zbus::interface(name = "org.freedesktop.PolicyKit1.Authority")]
    impl Authority {
        fn register_authentication_agent(
            &self,
            subject: (String, HashMap<String, OwnedValue>),
            _locale: String,
            object_path: String,
        ) {
            let session = subject
                .1
                .get("session-id")
                .and_then(|value| String::try_from(value.try_clone().ok()?).ok())
                .unwrap_or_default();
            self.registrations
                .lock()
                .unwrap()
                .push(format!("{session} {object_path}"));
        }
    }

    #[tokio::test]
    async fn agent_registers_again_when_polkitd_restarts() {
        let bus = crate::test_bus::Bus::start();
        let first = Authority::default();
        let registrations = Arc::clone(&first.registrations);
        let authority = bus
            .serve(AUTHORITY, "/org/freedesktop/PolicyKit1/Authority", first)
            .await;
        let system = bus.client().await;
        let (events, _shown) = mpsc::unbounded_channel();
        let (_commands, receiver) = mpsc::unbounded_channel();
        let agent = tokio::spawn(async move { serve(&system, "c7", events, receiver).await });
        let wait_for = async |count: usize| {
            for _ in 0..200 {
                if registrations.lock().unwrap().len() >= count {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            panic!("expected {count} registrations");
        };
        wait_for(1).await;
        drop(authority);
        let restarted = Authority {
            registrations: Arc::clone(&registrations),
        };
        let _authority = bus
            .serve(
                AUTHORITY,
                "/org/freedesktop/PolicyKit1/Authority",
                restarted,
            )
            .await;
        wait_for(2).await;
        tokio::time::sleep(REREGISTER_DELAY * 2).await;
        assert_eq!(
            *registrations.lock().unwrap(),
            [format!("c7 {AGENT_PATH}"), format!("c7 {AGENT_PATH}")]
        );
        assert!(!agent.is_finished());
    }
}
