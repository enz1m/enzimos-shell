//! Native password prompts for the oo7 Secret Service daemon.
//!
//! oo7 asks `dev.enzui.SecretPrompter1.Begin` for every graphical prompt in an
//! enzUI session: unlocking a keyring, creating one, and changing a keyring's
//! password. The answers go back to the daemon's request object over the
//! `org.kde.secretprompter.request` interface, one password per file
//! descriptor. The older `org.kde.secretprompter` methods stay available for a
//! daemon that predates `Begin`.

use enzui_security::secret::SecretText;
use iced::futures::StreamExt;
use std::{
    collections::HashMap,
    io::Write,
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::mpsc;
use zbus::{
    message::Header,
    zvariant::{OwnedFd, OwnedObjectPath, OwnedValue},
};

pub const BUS_NAME: &str = "dev.enzui.SecretPrompter";
const INTERFACE: &str = "org.kde.secretprompter.request";
const MAX_PENDING: usize = 8;
const MAX_SECRET: usize = 4096;

/// What the credential service asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The keyring's password, to open it.
    Unlock,
    /// A password for a new keyring.
    Create,
    /// A new password for an existing keyring, and its current one when the
    /// keyring is locked.
    Change { current_required: bool },
}

/// The installed app that asked, when the service could tell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub id: String,
    pub name: String,
    pub icon: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub enum Event {
    Begin {
        id: u64,
        kind: Kind,
        label: String,
        /// The keyring that the account password opens at sign-in.
        login: bool,
        app: Option<App>,
        activation: Option<SecretText>,
    },
    Retry {
        id: u64,
    },
    Done {
        id: u64,
    },
}

#[derive(Clone, Debug)]
pub enum Command {
    Answer {
        id: u64,
        password: SecretText,
    },
    Change {
        id: u64,
        current: SecretText,
        new: SecretText,
    },
    Cancel {
        id: u64,
    },
}

type Pending = Arc<Mutex<HashMap<u64, mpsc::Sender<Command>>>>;
struct Prompter {
    events: mpsc::Sender<Event>,
    pending: Pending,
    next: std::sync::atomic::AtomicU64,
}

struct Prompt<'a> {
    request: OwnedObjectPath,
    label: &'a str,
    kind: Kind,
    activation_token: &'a str,
    unit: Option<String>,
    login: bool,
}

/// The app ID in a systemd unit name that the desktop or Flatpak started an
/// app in, such as `app-flatpak-io.github.enzui.Music-4356.scope` or
/// `app-enzui-io.github.enzui.Files@3.service`. `installed` says whether a
/// candidate ID has a desktop entry; launcher prefixes are dropped until one
/// does.
pub fn app_id_from_unit(unit: &str, installed: impl Fn(&str) -> bool) -> Option<String> {
    let stem = unit
        .strip_suffix(".scope")
        .or_else(|| unit.strip_suffix(".service"))?;
    let rest = stem.strip_prefix("app-")?;
    let rest = match rest.split_once('@') {
        Some((name, _)) => name,
        None => match rest.rsplit_once('-') {
            Some((name, tail))
                if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_hexdigit()) =>
            {
                name
            }
            _ => rest,
        },
    };
    let name = rest.replace("\\x2d", "-");
    let mut candidate = name.as_str();
    loop {
        let valid = !candidate.is_empty()
            && candidate.len() <= 255
            && candidate.contains('.')
            && candidate
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
        if valid && installed(candidate) {
            return Some(candidate.to_owned());
        }
        candidate = candidate.split_once('-')?.1;
    }
}

fn identify(unit: Option<&str>) -> Option<App> {
    let id = app_id_from_unit(unit?, |id| {
        crate::default_apps::desktop_file(&format!("{id}.desktop")).is_some()
    })?;
    let (name, icon) = crate::default_apps::app_identity(&format!("{id}.desktop"))?;
    Some(App { id, name, icon })
}

impl Prompter {
    async fn begin(
        &self,
        prompt: Prompt<'_>,
        header: Header<'_>,
        connection: &zbus::Connection,
    ) -> zbus::fdo::Result<()> {
        let Prompt {
            request,
            label,
            kind,
            activation_token,
            unit,
            login,
        } = prompt;
        let sender = header
            .sender()
            .ok_or_else(|| zbus::fdo::Error::AccessDenied("Missing sender".into()))?
            .to_string();
        let bus = zbus::fdo::DBusProxy::new(connection).await?;
        let owner = bus
            .get_name_owner(
                zbus::names::BusName::try_from("org.freedesktop.secrets")
                    .map_err(zbus::Error::from)?,
            )
            .await?;
        if sender != owner.as_str() || !request.as_str().starts_with("/org/plasma/keyring/Prompt/")
        {
            return Err(zbus::fdo::Error::AccessDenied(
                "Only the credential service may request a prompt".into(),
            ));
        }
        if label.len() > 512 || label.chars().any(char::is_control) {
            return Err(zbus::fdo::Error::InvalidArgs(
                "Invalid keyring label".into(),
            ));
        }
        let id = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (commands, receiver) = mpsc::channel(2);
        {
            let mut pending = self
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if pending.len() >= MAX_PENDING {
                return Err(zbus::fdo::Error::LimitsExceeded(
                    "Too many password prompts".into(),
                ));
            }
            pending.insert(id, commands);
        }
        let events = self.events.clone();
        let pending = Arc::clone(&self.pending);
        let connection = connection.clone();
        let label = label.to_owned();
        let activation = (!activation_token.is_empty()
            && activation_token.len() <= 4096
            && !activation_token.chars().any(char::is_control))
        .then(|| SecretText::new(activation_token.to_owned()));
        tokio::spawn(async move {
            let app = tokio::task::spawn_blocking(move || identify(unit.as_deref()))
                .await
                .ok()
                .flatten();
            let work = conversation(
                &connection,
                &sender,
                request.as_str(),
                Event::Begin {
                    id,
                    kind,
                    label,
                    login,
                    app,
                    activation,
                },
                &events,
                receiver,
            );
            let accepted = matches!(
                tokio::time::timeout(Duration::from_secs(300), work).await,
                Ok(Ok(true))
            );
            // Cleanup also runs when the daemon disappears or the request times out.
            if let Ok(proxy) =
                zbus::Proxy::new(&connection, sender.as_str(), request.as_str(), INTERFACE).await
            {
                if !accepted {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(2),
                        proxy.call::<_, _, i32>("Rejected", &()),
                    )
                    .await;
                }
                let _ = tokio::time::timeout(
                    Duration::from_secs(2),
                    proxy.call::<_, _, ()>("Dismissed", &()),
                )
                .await;
            }
            pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&id);
            let _ = events.send(Event::Done { id }).await;
        });
        Ok(())
    }
}

struct Current(Arc<Prompter>);

#[zbus::interface(name = "dev.enzui.SecretPrompter1")]
impl Current {
    /// Starts a prompt. `kind` is `unlock`, `create` or `change`. `options`
    /// may hold `collection` (the keyring's label), `unit` (the systemd unit
    /// of the app that asked), `activation-token` and, for `change`,
    /// `current-required`.
    async fn begin(
        &self,
        request: OwnedObjectPath,
        kind: &str,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> zbus::fdo::Result<()> {
        let text = |key: &str| {
            options
                .get(key)
                .and_then(|value| String::try_from(value.try_clone().ok()?).ok())
                .unwrap_or_default()
        };
        let kind = match kind {
            "unlock" => Kind::Unlock,
            "create" => Kind::Create,
            "change" => Kind::Change {
                current_required: options
                    .get("current-required")
                    .and_then(|value| bool::try_from(value).ok())
                    .unwrap_or(true),
            },
            _ => {
                return Err(zbus::fdo::Error::InvalidArgs("Unknown prompt kind".into()));
            }
        };
        let label = text("collection");
        let token = text("activation-token");
        let unit = Some(text("unit")).filter(|unit| {
            !unit.is_empty() && unit.len() <= 255 && unit.chars().all(|c| c.is_ascii_graphic())
        });
        self.0
            .begin(
                Prompt {
                    request,
                    label: &label,
                    kind,
                    activation_token: &token,
                    unit,
                    login: options
                        .get("login")
                        .and_then(|value| bool::try_from(value).ok())
                        .unwrap_or(false),
                },
                header,
                connection,
            )
            .await
    }
}

/// The interface oo7 used before `dev.enzui.SecretPrompter1`.
struct Legacy(Arc<Prompter>);

#[zbus::interface(name = "org.kde.secretprompter")]
impl Legacy {
    async fn unlock_collection_prompt(
        &self,
        request: OwnedObjectPath,
        window_id: &str,
        activation_token: &str,
        collection_name: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> zbus::fdo::Result<()> {
        let _ = window_id;
        self.0
            .begin(
                Prompt {
                    request,
                    label: collection_name,
                    kind: Kind::Unlock,
                    activation_token,
                    unit: None,
                    login: collection_name.eq_ignore_ascii_case("login"),
                },
                header,
                connection,
            )
            .await
    }
    async fn create_collection_prompt(
        &self,
        request: OwnedObjectPath,
        window_id: &str,
        activation_token: &str,
        collection_name: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> zbus::fdo::Result<()> {
        let _ = window_id;
        self.0
            .begin(
                Prompt {
                    request,
                    label: collection_name,
                    kind: Kind::Create,
                    activation_token,
                    unit: None,
                    login: false,
                },
                header,
                connection,
            )
            .await
    }
}

/// A socket holding `secret`, closed for writing, for the daemon to read.
fn secret_fd(secret: &str) -> std::io::Result<OwnedFd> {
    let (reader, mut writer) = UnixStream::pair()?;
    reader.set_nonblocking(true)?;
    writer.write_all(secret.as_bytes())?;
    writer.shutdown(std::net::Shutdown::Write)?;
    Ok(OwnedFd::from(std::os::fd::OwnedFd::from(reader)))
}

async fn conversation(
    connection: &zbus::Connection,
    sender: &str,
    path: &str,
    event: Event,
    events: &mpsc::Sender<Event>,
    mut commands: mpsc::Receiver<Command>,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    let Event::Begin { id, .. } = event else {
        return Err("a prompt request is required".into());
    };
    let proxy = zbus::Proxy::new(connection, sender, path, INTERFACE).await?;
    let mut dismiss = proxy.receive_signal("Dismiss").await?;
    events.send(event).await?;
    let mut owner_check = tokio::time::interval(Duration::from_secs(1));
    let bus = zbus::fdo::DBusProxy::new(connection).await?;
    loop {
        let command = tokio::select! {
            _ = dismiss.next() => break,
            _ = owner_check.tick() => {
                let owner = bus.get_name_owner(zbus::names::BusName::try_from("org.freedesktop.secrets")?).await;
                if !owner.is_ok_and(|owner| owner.as_str() == sender) { break; }
                continue;
            },
            command = commands.recv() => command,
        };
        let result: i32 = match command {
            Some(Command::Answer { password, .. }) => {
                if password.is_empty() || password.expose_secret().len() > MAX_SECRET {
                    continue;
                }
                let fd = secret_fd(password.expose_secret())?;
                drop(password);
                tokio::time::timeout(Duration::from_secs(10), proxy.call("Accepted", &(fd,)))
                    .await??
            }
            Some(Command::Change { current, new, .. }) => {
                if new.is_empty()
                    || new.expose_secret().len() > MAX_SECRET
                    || current.expose_secret().len() > MAX_SECRET
                {
                    continue;
                }
                let current_fd = secret_fd(current.expose_secret())?;
                let new_fd = secret_fd(new.expose_secret())?;
                drop((current, new));
                tokio::time::timeout(
                    Duration::from_secs(10),
                    proxy.call("AcceptedChange", &(current_fd, new_fd)),
                )
                .await??
            }
            Some(Command::Cancel { .. }) | None => break,
        };
        if result == 0 {
            return Ok(true);
        }
        events.send(Event::Retry { id }).await?;
    }
    Ok(false)
}

pub async fn run(
    events: mpsc::Sender<Event>,
    commands: mpsc::Receiver<Command>,
) -> Result<(), String> {
    serve(
        zbus::connection::Builder::session().map_err(|e| e.to_string())?,
        events,
        commands,
    )
    .await
}
async fn serve(
    builder: zbus::connection::Builder<'_>,
    events: mpsc::Sender<Event>,
    mut commands: mpsc::Receiver<Command>,
) -> Result<(), String> {
    let pending: Pending = Arc::default();
    let prompter = Arc::new(Prompter {
        events,
        pending: Arc::clone(&pending),
        next: std::sync::atomic::AtomicU64::new(1),
    });
    let _connection = builder
        .name(BUS_NAME)
        .map_err(|e| e.to_string())?
        .serve_at("/SecretPrompter", Current(Arc::clone(&prompter)))
        .map_err(|e| e.to_string())?
        .serve_at("/SecretPrompter", Legacy(prompter))
        .map_err(|e| e.to_string())?
        .build()
        .await
        .map_err(|e| e.to_string())?;
    while let Some(command) = commands.recv().await {
        let id = match &command {
            Command::Answer { id, .. } | Command::Change { id, .. } | Command::Cancel { id } => *id,
        };
        let target = pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&id)
            .cloned();
        if let Some(target) = target {
            let _ = target.try_send(command);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, Read},
        process::{Child, Stdio},
    };
    struct Bus(Child);
    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    struct Callback {
        seen: Arc<Mutex<Vec<Vec<u8>>>>,
        rejected: Arc<std::sync::atomic::AtomicBool>,
    }
    #[zbus::interface(name = "org.kde.secretprompter.request")]
    impl Callback {
        fn accepted(&self, fd: OwnedFd) -> i32 {
            let mut file = std::fs::File::from(std::os::fd::OwnedFd::from(fd));
            let mut value = Vec::new();
            file.read_to_end(&mut value).unwrap();
            let correct = value == b"fixture-correct";
            self.seen.lock().unwrap().push(value);
            if correct { 0 } else { 1 }
        }
        fn accepted_change(&self, current: OwnedFd, new: OwnedFd) -> i32 {
            let read = |fd: OwnedFd| {
                let mut file = std::fs::File::from(std::os::fd::OwnedFd::from(fd));
                let mut value = Vec::new();
                file.read_to_end(&mut value).unwrap();
                value
            };
            let (current, new) = (read(current), read(new));
            let correct = current == b"fixture-correct";
            self.seen
                .lock()
                .unwrap()
                .push([current, b"->".to_vec(), new].concat());
            if correct { 0 } else { 1 }
        }
        fn rejected(&self) -> i32 {
            self.rejected
                .store(true, std::sync::atomic::Ordering::SeqCst);
            0
        }
        fn dismissed(&self) {}
    }
    #[tokio::test]
    async fn keyring_prompt_routes_secrets_only_to_the_owner_and_recovers_from_retry_and_cancel() {
        let mut child = std::process::Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut address = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        let _bus = Bus(child);
        let address = address.trim();
        let path = "/org/plasma/keyring/Prompt/p1";
        let seen = Arc::default();
        let rejected = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let daemon = zbus::connection::Builder::address(address)
            .unwrap()
            .name("org.freedesktop.secrets")
            .unwrap()
            .serve_at(
                path,
                Callback {
                    seen: Arc::clone(&seen),
                    rejected: Arc::clone(&rejected),
                },
            )
            .unwrap()
            .build()
            .await
            .unwrap();
        let (events, mut incoming) = mpsc::channel(16);
        let (commands, receiver) = mpsc::channel(16);
        let server = tokio::spawn(serve(
            zbus::connection::Builder::address(address).unwrap(),
            events,
            receiver,
        ));
        let client = zbus::connection::Builder::address(address)
            .unwrap()
            .build()
            .await
            .unwrap();
        let bus = zbus::fdo::DBusProxy::new(&client).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !bus
                .name_has_owner(zbus::names::BusName::try_from(BUS_NAME).unwrap())
                .await
                .unwrap()
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let args = (OwnedObjectPath::try_from(path).unwrap(), "", "", "Login");
        let rogue = zbus::Proxy::new(
            &client,
            BUS_NAME,
            "/SecretPrompter",
            "org.kde.secretprompter",
        )
        .await
        .unwrap();
        assert!(
            rogue
                .call::<_, _, ()>("UnlockCollectionPrompt", &args)
                .await
                .is_err()
        );
        assert!(
            incoming.try_recv().is_err(),
            "an unrelated app must not open password prompts"
        );
        let owner = zbus::Proxy::new(
            &daemon,
            BUS_NAME,
            "/SecretPrompter",
            "org.kde.secretprompter",
        )
        .await
        .unwrap();
        owner
            .call::<_, _, ()>("UnlockCollectionPrompt", &args)
            .await
            .unwrap();
        let Some(Event::Begin { id, kind, .. }) = incoming.recv().await else {
            panic!("missing prompt");
        };
        assert_eq!(kind, Kind::Unlock);
        commands
            .send(Command::Answer {
                id,
                password: SecretText::new("fixture-wrong".into()),
            })
            .await
            .unwrap();
        assert!(matches!(incoming.recv().await, Some(Event::Retry { id: retry }) if retry == id));
        commands
            .send(Command::Answer {
                id,
                password: SecretText::new("fixture-correct".into()),
            })
            .await
            .unwrap();
        assert!(matches!(incoming.recv().await, Some(Event::Done { id: done }) if done == id));
        assert_eq!(
            *seen.lock().unwrap(),
            [b"fixture-wrong".to_vec(), b"fixture-correct".to_vec()]
        );
        assert!(
            !rejected.load(std::sync::atomic::Ordering::SeqCst),
            "a successful unlock must not be cancelled afterwards"
        );
        owner
            .call::<_, _, ()>("CreateCollectionPrompt", &args)
            .await
            .unwrap();
        let Some(Event::Begin { id, kind, .. }) = incoming.recv().await else {
            panic!("missing create prompt");
        };
        assert_eq!(kind, Kind::Create);
        commands.send(Command::Cancel { id }).await.unwrap();
        assert!(matches!(incoming.recv().await, Some(Event::Done { id: done }) if done == id));
        assert!(rejected.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(
            seen.lock().unwrap().len(),
            2,
            "cancellation must send no password"
        );
        let current = zbus::Proxy::new(
            &daemon,
            BUS_NAME,
            "/SecretPrompter",
            "dev.enzui.SecretPrompter1",
        )
        .await
        .unwrap();
        let mut options: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();
        options.insert("collection", "Login".into());
        options.insert("current-required", true.into());
        options.insert("login", true.into());
        options.insert("unit", "app-flatpak-org.example.Missing-12.scope".into());
        let request = OwnedObjectPath::try_from(path).unwrap();
        let rogue_current = zbus::Proxy::new(
            &client,
            BUS_NAME,
            "/SecretPrompter",
            "dev.enzui.SecretPrompter1",
        )
        .await
        .unwrap();
        assert!(
            rogue_current
                .call::<_, _, ()>("Begin", &(&request, "change", &options))
                .await
                .is_err()
        );
        assert!(
            current
                .call::<_, _, ()>("Begin", &(&request, "rename", &options))
                .await
                .is_err(),
            "an unknown prompt kind is refused"
        );
        current
            .call::<_, _, ()>("Begin", &(&request, "change", &options))
            .await
            .unwrap();
        let Some(Event::Begin {
            id,
            kind,
            label,
            login,
            app,
            ..
        }) = incoming.recv().await
        else {
            panic!("missing change prompt");
        };
        assert_eq!(
            kind,
            Kind::Change {
                current_required: true
            }
        );
        assert_eq!((label.as_str(), login, app), ("Login", true, None));
        commands
            .send(Command::Change {
                id,
                current: SecretText::new("fixture-wrong".into()),
                new: SecretText::new("fixture-new".into()),
            })
            .await
            .unwrap();
        assert!(matches!(incoming.recv().await, Some(Event::Retry { id: retry }) if retry == id));
        commands
            .send(Command::Change {
                id,
                current: SecretText::new("fixture-correct".into()),
                new: SecretText::new("fixture-new".into()),
            })
            .await
            .unwrap();
        assert!(matches!(incoming.recv().await, Some(Event::Done { id: done }) if done == id));
        assert_eq!(
            seen.lock().unwrap()[2..],
            [
                b"fixture-wrong->fixture-new".to_vec(),
                b"fixture-correct->fixture-new".to_vec()
            ]
        );
        server.abort();
        let _ = server.await;
    }

    #[test]
    fn the_asking_app_is_named_from_its_unit() {
        let installed = |id: &str| matches!(id, "io.github.enzui.Music" | "org.example.Two-Words");
        assert_eq!(
            app_id_from_unit("app-flatpak-io.github.enzui.Music-4356.scope", installed).as_deref(),
            Some("io.github.enzui.Music")
        );
        assert_eq!(
            app_id_from_unit("app-enzui-io.github.enzui.Music@3a.service", installed).as_deref(),
            Some("io.github.enzui.Music")
        );
        assert_eq!(
            app_id_from_unit("app-enzui-org.example.Two\\x2dWords-9f2c.scope", installed)
                .as_deref(),
            Some("org.example.Two-Words")
        );
        assert_eq!(app_id_from_unit("oo7-portal.service", installed), None);
        assert_eq!(
            app_id_from_unit("app-flatpak-org.example.Other-1.scope", installed),
            None
        );
    }
}
