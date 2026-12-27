//! UDisks2 removable-drive automount and unlock notifications.
//!
//! Automount requires a hotplugged volume in the active, unlocked seat session and HintAuto.
//! Existing/internal volumes stay untouched; polkit owns authorization.

use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzui_security::secret::SecretText;
use iced::futures::StreamExt;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

const UDISKS: &str = "org.freedesktop.UDisks2";
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
const ENCRYPTED: &str = "org.freedesktop.UDisks2.Encrypted";
const PARTITION: &str = "org.freedesktop.UDisks2.Partition";
const JOB: &str = "org.freedesktop.UDisks2.Job";

/// The GPT partition attribute that asks desktops not to mount a volume by
/// themselves. Drives prepared for backups have it.
const NO_AUTOMOUNT: u64 = 1 << 63;

/// An eject still running after this shows a notification until it is done.
const QUICK_EJECT: std::time::Duration = std::time::Duration::from_secs(1);

/// The drives this process is ejecting, by object path.
static EJECTING: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Keeps a drive in [`EJECTING`] for as long as it lives.
struct Writing(String);

impl Writing {
    fn begin(path: &str) -> Self {
        if let Ok(mut ejecting) = EJECTING.lock() {
            ejecting.push(path.to_owned());
        }
        Self(path.to_owned())
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        if let Ok(mut ejecting) = EJECTING.lock()
            && let Some(index) = ejecting.iter().position(|path| *path == self.0)
        {
            ejecting.swap_remove(index);
        }
    }
}

type Interfaces = HashMap<String, HashMap<String, OwnedValue>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    pub path: String,
    pub label: String,
    filesystem: bool,
    encrypted: bool,
    ignore: bool,
    auto: bool,
    system: bool,
    cleartext: bool,
    mounted: bool,
    by_hand: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    Mount,
    Offer,
    Unlock,
}

/// What a newly attached volume calls for.
#[must_use]
pub fn plan(volume: &Volume) -> Option<Plan> {
    if volume.ignore || volume.system || volume.mounted {
        return None;
    }
    // A cleartext device is mounted by the unlock dialog that opened it.
    if volume.filesystem && !volume.cleartext {
        Some(if volume.auto {
            Plan::Mount
        } else {
            Plan::Offer
        })
    } else if volume.encrypted {
        Some(Plan::Unlock)
    } else {
        None
    }
}

fn get<T: TryFrom<OwnedValue>>(properties: &HashMap<String, OwnedValue>, key: &str) -> Option<T> {
    properties
        .get(key)
        .and_then(|value| T::try_from(value.clone()).ok())
}

/// The volume an object's interfaces describe, if it is a block device.
#[must_use]
pub fn volume(path: &str, interfaces: &Interfaces) -> Option<Volume> {
    let block = interfaces.get(BLOCK)?;
    let usage: String = get(block, "IdUsage").unwrap_or_default();
    let label: String = get::<String>(block, "IdLabel")
        .filter(|l| !l.trim().is_empty())
        .or_else(|| get::<String>(block, "HintName").filter(|l| !l.trim().is_empty()))
        .unwrap_or_else(
            || match get::<u64>(block, "Size").filter(|size| *size > 0) {
                Some(size) => {
                    tr!("shell-drive-2", "arg0" => size_text(size))
                }
                None => tr("shell-drive").into(),
            },
        );
    let backing: Option<OwnedObjectPath> = get(block, "CryptoBackingDevice");
    let mounted = interfaces
        .get(FILESYSTEM)
        .and_then(|fs| get::<Vec<Vec<u8>>>(fs, "MountPoints"))
        .is_some_and(|points| !points.is_empty());
    Some(Volume {
        path: path.to_owned(),
        label: label.chars().filter(|c| !c.is_control()).take(64).collect(),
        filesystem: usage == "filesystem" && interfaces.contains_key(FILESYSTEM),
        encrypted: usage == "crypto" && interfaces.contains_key(ENCRYPTED),
        ignore: get(block, "HintIgnore").unwrap_or(false),
        auto: get(block, "HintAuto").unwrap_or(false),
        system: get(block, "HintSystem").unwrap_or(true),
        cleartext: backing.is_some_and(|path| path.as_str() != "/"),
        mounted,
        by_hand: interfaces
            .get(PARTITION)
            .and_then(|partition| get::<u64>(partition, "Flags"))
            .is_some_and(|flags| flags & NO_AUTOMOUNT != 0),
    })
}

fn size_text(bytes: u64) -> String {
    let gigabytes = bytes as f64 / 1e9;
    if gigabytes >= 1.0 {
        tr!("shell-gb-3", "arg0" => enzimos_shell::i18n::number(format!("{gigabytes:.0}")))
    } else {
        tr!("shell-mb-5", "arg0" => enzimos_shell::i18n::number(format!("{:.0}", bytes as f64 / 1e6)))
    }
}

/// Accepts removable-media mount roots and /mnt paths that are safe for launcher arguments.
#[must_use]
pub fn openable(mount: &Path) -> bool {
    let text = mount.to_string_lossy();
    ["/run/media/", "/media/", "/mnt/"]
        .iter()
        .any(|root| text.starts_with(root))
        && !text.contains("/../")
        && !text.chars().any(char::is_control)
        && mount.is_absolute()
}

#[derive(Clone, Debug)]
pub enum Event {
    Open(PathBuf),
    Error(String),
}

#[derive(Clone, Debug)]
enum Pending {
    Mounted {
        path: String,
        mount: PathBuf,
        label: String,
        backing: Option<String>,
    },
    Locked {
        path: String,
        label: String,
    },
    Offered {
        path: String,
        label: String,
    },
}

impl Pending {
    fn concerns(&self, object: &str) -> bool {
        match self {
            Pending::Mounted { path, backing, .. } => {
                path == object || backing.as_deref() == Some(object)
            }
            Pending::Locked { path, .. } | Pending::Offered { path, .. } => path == object,
        }
    }
}

struct Unlocked {
    backing: String,
    cleartext: String,
    mount: PathBuf,
    label: String,
}

/// Watches UDisks2 for the lifetime of the login.
pub fn subscription() -> iced::Subscription<Event> {
    iced::Subscription::run(stream)
}

fn stream() -> impl iced::futures::Stream<Item = Event> {
    use iced::futures::SinkExt;
    iced::stream::channel(4, async |mut output| {
        loop {
            if let Err(error) = watch(&mut output).await {
                let _ = output.send(Event::Error(error)).await;
            }
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        }
    })
}

async fn watch(output: &mut iced::futures::channel::mpsc::Sender<Event>) -> Result<(), String> {
    use iced::futures::SinkExt;
    let system = zbus::Connection::system()
        .await
        .map_err(|_| tr("shell-no-system-bus"))?;
    let session = zbus::Connection::session()
        .await
        .map_err(|_| tr("shell-no-session-bus"))?;
    let manager = zbus::Proxy::new(
        &system,
        UDISKS,
        "/org/freedesktop/UDisks2",
        "org.freedesktop.DBus.ObjectManager",
    )
    .await
    .map_err(|_| tr("shell-udisks2-is-not-available"))?;
    // Trigger UDisks activation so it begins emitting hotplug signals.
    let _: HashMap<OwnedObjectPath, Interfaces> = manager
        .call("GetManagedObjects", &())
        .await
        .map_err(|_| tr("shell-udisks2-is-not-available"))?;
    let mut added = manager
        .receive_signal("InterfacesAdded")
        .await
        .map_err(|_| tr("shell-udisks2-is-not-available"))?;
    let mut removed = manager
        .receive_signal("InterfacesRemoved")
        .await
        .map_err(|_| tr("shell-udisks2-is-not-available"))?;
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.Notifications")
        .and_then(|rule| rule.member("ActionInvoked"))
        .map(zbus::match_rule::Builder::build)
        .map_err(|_| tr("shell-notification-actions-are-unavailable"))?;
    let mut actions = zbus::MessageStream::for_match_rule(rule, &session, Some(16))
        .await
        .map_err(|_| tr("shell-notification-actions-are-unavailable"))?;
    let properties = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(UDISKS)
        .and_then(|rule| rule.interface("org.freedesktop.DBus.Properties"))
        .and_then(|rule| rule.member("PropertiesChanged"))
        .and_then(|rule| rule.path_namespace("/org/freedesktop/UDisks2/block_devices"))
        .map(zbus::match_rule::Builder::build)
        .map_err(|_| tr("shell-udisks2-is-not-available"))?;
    let mut changed = zbus::MessageStream::for_match_rule(properties, &system, Some(64))
        .await
        .map_err(|_| tr("shell-udisks2-is-not-available"))?;
    let mut pending: HashMap<u32, Pending> = HashMap::new();
    let mut waiting: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut handled: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut unlocking = std::collections::HashSet::new();
    let (unlocked_tx, mut unlocked) =
        tokio::sync::mpsc::unbounded_channel::<(u32, Option<Unlocked>)>();
    let (kept_tx, mut kept) = tokio::sync::mpsc::unbounded_channel::<(Pending, String)>();
    loop {
        tokio::select! {
            Some((item, error)) = kept.recv() => {
                let Pending::Mounted { label, .. } = &item else { continue };
                if let Ok(retry) = not_removed(&session, label, &error, &["eject", tr("shell-retry")]).await {
                    pending.insert(retry, item);
                }
            }
            Some((notification, done)) = unlocked.recv() => {
                unlocking.remove(&notification);
                let Some(done) = done else { continue };
                if pending.remove(&notification).is_none() {
                    continue;
                }
                close(&session, notification).await;
                let id = notify(&session, &format!("{} unlocked", done.label), tr("shell-ready-to-use"), &["open", tr("shell-open"), "eject", tr("shell-eject")], true).await;
                if let Ok(id) = id {
                    pending.insert(id, Pending::Mounted { path: done.cleartext, mount: done.mount.clone(), label: done.label, backing: Some(done.backing) });
                }
                if output.send(Event::Open(done.mount)).await.is_err() {
                    return Ok(());
                }
            }
            signal = removed.next() => {
                let Some(signal) = signal else { return Err("UDisks2 stopped".into()) };
                let Ok((path, interfaces)) = signal.body().deserialize::<(OwnedObjectPath, Vec<String>)>() else { continue };
                if !interfaces.iter().any(|name| name == BLOCK) {
                    continue;
                }
                waiting.remove(path.as_str());
                handled.remove(path.as_str());
                let gone: Vec<u32> = pending.iter().filter(|(_, item)| item.concerns(path.as_str())).map(|(id, _)| *id).collect();
                for id in gone {
                    pending.remove(&id);
                    close(&session, id).await;
                }
            }
            signal = added.next() => {
                let Some(signal) = signal else { return Err("UDisks2 stopped".into()) };
                let Ok((path, interfaces)) = signal.body().deserialize::<(OwnedObjectPath, Interfaces)>() else { continue };
                // UDisks2 adds Filesystem or Encrypted once it has probed a
                // device, in a signal of its own: read the whole object.
                if ![BLOCK, FILESYSTEM, ENCRYPTED].iter().any(|name| interfaces.contains_key(*name)) || handled.contains(path.as_str()) {
                    continue;
                }
                if waiting.len() < 64 {
                    waiting.insert(path.to_string());
                }
                if arrive(&system, &manager, &session, path.as_str(), &mut pending).await {
                    waiting.remove(path.as_str());
                    handled.insert(path.to_string());
                }
            }
            message = changed.next() => {
                let Some(Ok(message)) = message else { return Err("UDisks2 stopped".into()) };
                let Some(path) = message.header().path().map(std::string::ToString::to_string) else { continue };
                if !waiting.contains(&path) {
                    continue;
                }
                if arrive(&system, &manager, &session, &path, &mut pending).await {
                    waiting.remove(&path);
                    handled.insert(path);
                }
            }
            message = actions.next() => {
                let Some(Ok(message)) = message else { return Err(tr("shell-the-session-bus-closed").into()) };
                let Ok((id, key)) = message.body().deserialize::<(u32, String)>() else { continue };
                let Some(item) = pending.get(&id).cloned() else { continue };
                match (item, key.as_str()) {
                    (Pending::Mounted { mount, .. }, "open" | "default") => {
                        if output.send(Event::Open(mount)).await.is_err() {
                            return Ok(());
                        }
                    }
                    (item @ Pending::Mounted { .. }, "eject") => {
                        pending.remove(&id);
                        close(&session, id).await;
                        let Pending::Mounted { path, label, backing, .. } = &item else { continue };
                        let ejecting = Ejecting::start(&system, &session, path, label, backing.as_deref());
                        let kept = kept_tx.clone();
                        // Writing out a slow drive takes minutes; other drives go on meanwhile.
                        tokio::spawn(async move {
                            let result = match ejecting.quick().await {
                                Ok(result) => result,
                                Err(ejecting) => ejecting.finish().await,
                            };
                            if let Err(error) = result {
                                let _ = kept.send((item, error));
                            }
                        });
                    }
                    (Pending::Offered { path, label }, "mount" | "default") => {
                        pending.remove(&id);
                        close(&session, id).await;
                        match mount(&system, &path).await {
                            Ok(mount) => {
                                if let Ok(id) = notify(&session, &format!("{label} connected"), tr("shell-ready-to-use"), &["open", tr("shell-open"), "eject", tr("shell-eject")], true).await {
                                    pending.insert(id, Pending::Mounted { path, mount: mount.clone(), label, backing: None });
                                }
                                if output.send(Event::Open(mount)).await.is_err() {
                                    return Ok(());
                                }
                            }
                            Err(error) => {
                                if let Ok(retry) = notify(&session, &tr!("shell-could-not-be-opened", "arg0" => label.clone()), &error, &["mount", tr("shell-retry")], true).await {
                                    pending.insert(retry, Pending::Offered { path, label });
                                }
                            }
                        }
                    }
                    (Pending::Locked { path, label }, "unlock" | "default") if !unlocking.contains(&id) => {
                        match unlock_dialog(&path, label, id, unlocked_tx.clone()) {
                            Ok(()) => {
                                unlocking.insert(id);
                            }
                            Err(error) => {
                                let _ = output.send(Event::Error(error)).await;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

async fn arrive(
    system: &zbus::Connection,
    manager: &zbus::Proxy<'_>,
    session: &zbus::Connection,
    path: &str,
    pending: &mut HashMap<u32, Pending>,
) -> bool {
    // A partition can briefly expose the old filesystem at its offset
    // before UDisks wipes it. Read the partition and jobs together.
    let Ok(objects) = manager
        .call::<_, _, HashMap<OwnedObjectPath, Interfaces>>("GetManagedObjects", &())
        .await
    else {
        return false;
    };
    let Some((_, interfaces)) = objects.iter().find(|(p, _)| p.as_str() == path) else {
        return false;
    };
    if let Some(table) = interfaces
        .get(PARTITION)
        .and_then(|p| get::<OwnedObjectPath>(p, "Table"))
        && objects.values().filter_map(|o| o.get(JOB)).any(|job| {
            get::<String>(job, "Operation").as_deref() == Some("partition-create")
                && get::<Vec<OwnedObjectPath>>(job, "Objects")
                    .is_some_and(|targets| targets.contains(&table))
        })
    {
        return true;
    }
    let Some(volume) = volume(path, interfaces) else {
        return false;
    };
    if volume.ignore || volume.mounted || volume.by_hand {
        return true;
    }
    let Some(plan) = plan(&volume) else {
        return false;
    };
    if !session_in_use(system).await {
        return true;
    }
    match plan {
        Plan::Mount => match mount(system, &volume.path).await {
            Ok(mount) => {
                if let Ok(id) = notify(
                    session,
                    &tr!("shell-connected-3", "arg0" => volume.label.clone()),
                    tr("shell-ready-to-use"),
                    &["open", tr("shell-open"), "eject", tr("shell-eject")],
                    true,
                )
                .await
                {
                    pending.insert(
                        id,
                        Pending::Mounted {
                            path: volume.path,
                            mount,
                            label: volume.label,
                            backing: None,
                        },
                    );
                }
            }
            Err(error) => {
                if let Ok(id) = notify(
                    session,
                    &tr!("shell-could-not-be-opened", "arg0" => volume.label.clone()),
                    &error,
                    &["mount", tr("shell-retry")],
                    true,
                )
                .await
                {
                    pending.insert(
                        id,
                        Pending::Offered {
                            path: volume.path,
                            label: volume.label,
                        },
                    );
                }
            }
        },
        Plan::Offer => {
            if let Ok(id) = notify(
                session,
                &tr!("shell-connected-3", "arg0" => volume.label.clone()),
                tr("shell-mount-it-to-open-its-files"),
                &["mount", tr("shell-mount")],
                true,
            )
            .await
            {
                pending.insert(
                    id,
                    Pending::Offered {
                        path: volume.path,
                        label: volume.label,
                    },
                );
            }
        }
        Plan::Unlock => {
            if let Ok(id) = notify(
                session,
                &tr!("shell-is-encrypted", "arg0" => volume.label.clone()),
                tr("shell-unlock-it-with-its-passphrase-to-use-it"),
                &["unlock", tr("shell-unlock")],
                true,
            )
            .await
            {
                pending.insert(
                    id,
                    Pending::Locked {
                        path: volume.path,
                        label: volume.label,
                    },
                );
            }
        }
    }
    true
}

async fn session_in_use(system: &zbus::Connection) -> bool {
    if crate::session_lock::locking() {
        return false;
    }
    let Ok(id) = std::env::var("XDG_SESSION_ID") else {
        return false;
    };
    let active: Option<bool> = async {
        let manager = zbus::Proxy::new(
            system,
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        )
        .await
        .ok()?;
        let path: OwnedObjectPath = manager.call("GetSession", &(id.as_str(),)).await.ok()?;
        let session = zbus::Proxy::new(
            system,
            "org.freedesktop.login1",
            path,
            "org.freedesktop.login1.Session",
        )
        .await
        .ok()?;
        session.get_property("Active").await.ok()
    }
    .await;
    active == Some(true)
}

fn options() -> HashMap<&'static str, zbus::zvariant::Value<'static>> {
    HashMap::new()
}

async fn mount(system: &zbus::Connection, path: &str) -> Result<PathBuf, String> {
    let filesystem = zbus::Proxy::new(system, UDISKS, path.to_owned(), FILESYSTEM)
        .await
        .map_err(|_| tr("shell-the-drive-went-away"))?;
    let block = zbus::Proxy::new(system, UDISKS, path.to_owned(), BLOCK)
        .await
        .map_err(|_| tr("shell-the-drive-went-away"))?;
    let kind: String = block
        .get_property("IdType")
        .await
        .map_err(|error| udisks_error(&error))?;
    let mut opts = options();
    if matches!(kind.as_str(), "hfs" | "hfsplus" | "apfs") {
        opts.insert("options", zbus::zvariant::Value::from("ro"));
    }
    let mount: String = filesystem
        .call("Mount", &(opts,))
        .await
        .map_err(|error| udisks_error(&error))?;
    Ok(PathBuf::from(mount))
}

/// An eject under way, which ends only when the drive has everything written.
struct Ejecting {
    task: tokio::task::JoinHandle<Result<(), String>>,
    session: zbus::Connection,
    label: String,
}

impl Ejecting {
    fn start(
        system: &zbus::Connection,
        session: &zbus::Connection,
        path: &str,
        label: &str,
        backing: Option<&str>,
    ) -> Self {
        let (system, path) = (system.clone(), path.to_owned());
        let backing = backing.map(str::to_owned);
        let writing = Writing::begin(&path);
        Self {
            task: tokio::spawn(async move {
                let _writing = writing;
                eject(&system, &path, backing.as_deref()).await
            }),
            session: session.clone(),
            label: label.to_owned(),
        }
    }

    /// The result if it comes within [`QUICK_EJECT`].
    async fn quick(mut self) -> Result<Result<(), String>, Self> {
        match tokio::time::timeout(QUICK_EJECT, &mut self.task).await {
            Ok(result) => Ok(self.ended(result, false).await),
            Err(_) => Err(self),
        }
    }

    async fn finish(mut self) -> Result<(), String> {
        let progress = notify(
            &self.session,
            &tr!("shell-drive-finishing-writing", "arg0" => self.label.clone()),
            tr("shell-drive-do-not-unplug-yet"),
            &[],
            true,
        )
        .await;
        let result = (&mut self.task).await;
        if let Ok(id) = progress {
            close(&self.session, id).await;
        }
        self.ended(result, true).await
    }

    async fn ended(
        &self,
        result: Result<Result<(), String>, tokio::task::JoinError>,
        lasting: bool,
    ) -> Result<(), String> {
        result.unwrap_or_else(|_| Err(tr("shell-the-drive-did-not-respond").into()))?;
        let _ = notify(
            &self.session,
            &format!("{} can be removed", self.label),
            tr("shell-it-is-safe-to-unplug-it-now"),
            &[],
            lasting,
        )
        .await;
        Ok(())
    }
}

async fn not_removed(
    session: &zbus::Connection,
    label: &str,
    error: &str,
    actions: &[&str],
) -> Result<u32, String> {
    let summary = tr!("shell-drive-could-not-be-removed", "arg0" => label.to_owned());
    notify(session, &summary, error, actions, true).await
}

async fn eject(system: &zbus::Connection, path: &str, backing: Option<&str>) -> Result<(), String> {
    if let Some(result) = remove_with_mount_service(backing.unwrap_or(path)).await {
        return result;
    }
    eject_udisks(system, path, backing).await
}

async fn eject_udisks(
    system: &zbus::Connection,
    path: &str,
    backing: Option<&str>,
) -> Result<(), String> {
    let encrypted = match backing {
        Some(backing) => Some(
            zbus::Proxy::new(system, UDISKS, backing.to_owned(), ENCRYPTED)
                .await
                .map_err(|_| tr("shell-the-drive-went-away"))?,
        ),
        None => None,
    };
    let cleartext: OwnedObjectPath;
    let filesystem = match &encrypted {
        Some(encrypted) => {
            cleartext = encrypted
                .get_property("CleartextDevice")
                .await
                .map_err(|error| udisks_error(&error))?;
            cleartext.as_str()
        }
        None => path,
    };
    if filesystem != "/" {
        let filesystem = zbus::Proxy::new(system, UDISKS, filesystem.to_owned(), FILESYSTEM)
            .await
            .map_err(|_| tr("shell-the-drive-went-away"))?;
        match filesystem.call::<_, _, ()>("Unmount", &(options(),)).await {
            Ok(()) => {}
            Err(error) if method_error_is(&error, "org.freedesktop.UDisks2.Error.NotMounted") => {}
            Err(error) => return Err(udisks_error(&error)),
        }
    }
    let device = match (backing, encrypted) {
        (Some(backing), Some(encrypted)) => {
            if let Err(error) = encrypted.call::<_, _, ()>("Lock", &(options(),)).await
                && !method_error_is(&error, "org.freedesktop.UDisks2.Error.NotUnlocked")
            {
                return Err(udisks_error(&error));
            }
            backing
        }
        _ => path,
    };
    let block = zbus::Proxy::new(system, UDISKS, device.to_owned(), BLOCK)
        .await
        .map_err(|_| tr("shell-the-drive-went-away"))?;
    let drive_path: OwnedObjectPath = block
        .get_property("Drive")
        .await
        .map_err(|_| tr("shell-the-drive-went-away"))?;
    if drive_path.as_str() == "/" {
        return Ok(());
    }
    let drive = zbus::Proxy::new(
        system,
        UDISKS,
        drive_path.as_ref(),
        "org.freedesktop.UDisks2.Drive",
    )
    .await
    .map_err(|_| tr("shell-the-drive-went-away"))?;
    let ejectable: bool = drive.get_property("Ejectable").await.unwrap_or(false);
    let power_off: bool = drive.get_property("CanPowerOff").await.unwrap_or(false);
    if ejectable || power_off {
        let method = if ejectable { "Eject" } else { "PowerOff" };
        return drive
            .call(method, &(options(),))
            .await
            .map_err(|error| udisks_error(&error));
    }
    let manager = zbus::fdo::ObjectManagerProxy::builder(system)
        .destination(UDISKS)
        .map_err(|error| udisks_error(&error))?
        .path("/org/freedesktop/UDisks2")
        .map_err(|error| udisks_error(&error))?
        .build()
        .await
        .map_err(|error| udisks_error(&error))?;
    let objects = manager
        .get_managed_objects()
        .await
        .map_err(|_| tr("shell-the-drive-did-not-respond"))?;
    if objects.values().any(|interfaces| {
        interfaces
            .get(BLOCK)
            .and_then(|properties| get::<OwnedObjectPath>(properties, "Drive"))
            .as_ref()
            == Some(&drive_path)
            && interfaces
                .get(FILESYSTEM)
                .and_then(|properties| get::<Vec<Vec<u8>>>(properties, "MountPoints"))
                .is_some_and(|points| !points.is_empty())
    }) {
        return Err(tr("shell-unmount-all-volumes-before-removing-this-drive").into());
    }
    Ok(())
}

async fn remove_with_mount_service(path: &str) -> Option<Result<(), String>> {
    if !block_object(path) {
        return Some(Err(tr("shell-unexpected-drive").into()));
    }
    let (_, block) = path.rsplit_once('/')?;
    // The shared connection gives up on a call long before a slow drive has
    // everything written.
    let session = zbus::Connection::session().await.ok()?;
    let proxy = zbus::Proxy::new(
        &session,
        "dev.enzim.Mount1",
        "/dev/enzim/Mount1",
        "dev.enzim.Mount1",
    )
    .await
    .ok()?;
    let result = proxy
        .call::<_, _, ()>("SafelyRemove", &(format!("block:{block}"),))
        .await;
    match result {
        Ok(()) => Some(Ok(())),
        Err(error)
            if method_error_is(&error, "org.freedesktop.DBus.Error.ServiceUnknown")
                || method_error_is(&error, "org.freedesktop.DBus.Error.NameHasNoOwner") =>
        {
            None
        }
        Err(zbus::Error::MethodError(name, Some(message), _))
            if matches!(
                name.as_str(),
                "dev.enzim.Mount1.Error.Busy" | "dev.enzim.Mount1.Error.NotFound"
            ) =>
        {
            Some(Err(message
                .chars()
                .filter(|c| !c.is_control())
                .take(300)
                .collect()))
        }
        Err(error) if method_error_is(&error, "dev.enzim.Mount1.Error.Timeout") => {
            Some(Err(tr("shell-drive-still-writing").into()))
        }
        Err(error) => Some(Err(udisks_error(&error))),
    }
}

fn method_error_is(error: &zbus::Error, expected: &str) -> bool {
    matches!(error, zbus::Error::MethodError(name, _, _) if name.as_str() == expected)
}

/// A removable drive with a filesystem, mounted (by anyone: Files, this
/// shell, an administrator's `/etc/fstab` entry under `/mnt`) or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mounted {
    pub path: String,
    pub label: String,
    /// `None`: connected but not mounted.
    pub mount: Option<PathBuf>,
    /// Being ejected; it may be unmounted already while the rest is written out.
    pub ejecting: bool,
    backing: Option<String>,
}

/// The physical drive behind a block device, or the device itself without one.
fn drive_of(objects: &HashMap<OwnedObjectPath, Interfaces>, path: &str) -> String {
    let property = |path: &str, key| {
        objects
            .iter()
            .find(|(object, _)| object.as_str() == path)
            .and_then(|(_, interfaces)| get::<OwnedObjectPath>(interfaces.get(BLOCK)?, key))
            .filter(|found| found.as_str() != "/")
            .map(|found| found.to_string())
    };
    let device = property(path, "CryptoBackingDevice").unwrap_or_else(|| path.to_owned());
    property(&device, "Drive").unwrap_or(device)
}

/// The drives being ejected here or by another program. UDisks2 drops the mount
/// point at once and keeps the unmount job until everything is written out.
fn ejecting_drives(objects: &HashMap<OwnedObjectPath, Interfaces>) -> Vec<String> {
    let jobs = objects
        .values()
        .filter_map(|interfaces| interfaces.get(JOB))
        .filter(|job| {
            get::<String>(job, "Operation").is_some_and(|operation| {
                ["filesystem-unmount", "drive-eject"].contains(&operation.as_str())
            })
        })
        .filter_map(|job| get::<Vec<OwnedObjectPath>>(job, "Objects"))
        .flatten()
        .map(|path| path.to_string());
    let here = EJECTING.lock().map(|paths| paths.clone());
    here.unwrap_or_default()
        .into_iter()
        .chain(jobs)
        .map(|path| drive_of(objects, &path))
        .collect()
}

/// The removable drives connected now, by name; `None` without UDisks2.
pub async fn mounted() -> Option<Vec<Mounted>> {
    use std::os::unix::ffi::OsStringExt;
    let system = zbus::Connection::system().await.ok()?;
    let manager = zbus::Proxy::new(
        &system,
        UDISKS,
        "/org/freedesktop/UDisks2",
        "org.freedesktop.DBus.ObjectManager",
    )
    .await
    .ok()?;
    let objects: HashMap<OwnedObjectPath, Interfaces> =
        manager.call("GetManagedObjects", &()).await.ok()?;
    let ejecting = ejecting_drives(&objects);
    let mut found: Vec<Mounted> = objects
        .iter()
        .filter_map(|(path, interfaces)| {
            let volume = volume(path.as_str(), interfaces)?;
            if volume.ignore || volume.system || !volume.filesystem {
                return None;
            }
            let mount = match get::<Vec<Vec<u8>>>(interfaces.get(FILESYSTEM)?, "MountPoints")
                .unwrap_or_default()
                .into_iter()
                .next()
            {
                Some(mut point) => {
                    // Mount points are NUL-terminated.
                    point.retain(|byte| *byte != 0);
                    let mount = PathBuf::from(std::ffi::OsString::from_vec(point));
                    if !openable(&mount) {
                        return None;
                    }
                    Some(mount)
                }
                None => None,
            };
            let backing = get::<OwnedObjectPath>(interfaces.get(BLOCK)?, "CryptoBackingDevice")
                .filter(|path| path.as_str() != "/")
                .map(|path| path.to_string());
            Some(Mounted {
                ejecting: ejecting.contains(&drive_of(&objects, &volume.path)),
                path: volume.path,
                label: volume.label,
                mount,
                backing,
            })
        })
        .collect();
    found.sort_by(|a, b| a.label.cmp(&b.label).then_with(|| a.path.cmp(&b.path)));
    found.truncate(16);
    Some(found)
}

/// Mounts a connected drive where UDisks2 (and polkit) choose.
pub async fn mount_drive(drive: &Mounted) -> Result<PathBuf, String> {
    let system = zbus::Connection::system()
        .await
        .map_err(|_| tr("shell-no-system-bus"))?;
    mount(&system, &drive.path).await
}

/// Unmounts a drive (locking it again if it was unlocked) and powers it down.
/// Notifications follow a drive that takes longer than [`QUICK_EJECT`].
pub async fn eject_mounted(drive: &Mounted) -> Result<(), String> {
    let system = zbus::Connection::system()
        .await
        .map_err(|_| tr("shell-no-system-bus"))?;
    let session = crate::bus::session()
        .await
        .ok_or_else(|| tr("shell-no-session-bus"))?;
    let ejecting = Ejecting::start(
        &system,
        &session,
        &drive.path,
        &drive.label,
        drive.backing.as_deref(),
    );
    match ejecting.quick().await {
        Ok(result) => result,
        Err(ejecting) => {
            let label = drive.label.clone();
            tokio::spawn(async move {
                if let Err(error) = ejecting.finish().await {
                    let _ = not_removed(&session, &label, &error, &[]).await;
                }
            });
            Ok(())
        }
    }
}

/// Unmounts and ejects a drive using UDisks2.
pub async fn eject_mounted_udisks(drive: &Mounted) -> Result<(), String> {
    let system = zbus::Connection::system()
        .await
        .map_err(|_| tr("shell-no-system-bus"))?;
    eject_udisks(&system, &drive.path, drive.backing.as_deref()).await
}

fn udisks_error(error: &zbus::Error) -> String {
    let text = error.to_string();
    if text.contains("DeviceBusy") || text.contains("target is busy") {
        tr("shell-close-the-files-and-apps-that-are-using-it-then-try-again").into()
    } else if text.contains("NotAuthorized") {
        tr("shell-you-are-not-allowed-to-use-this-drive").into()
    } else {
        tr("shell-the-drive-did-not-respond").into()
    }
}

async fn notify(
    session: &zbus::Connection,
    summary: &str,
    body: &str,
    actions: &[&str],
    lasting: bool,
) -> Result<u32, String> {
    let proxy = notifications(session)
        .await
        .ok_or_else(|| tr("shell-no-notification-service"))?;
    let mut hints = HashMap::<&str, zbus::zvariant::Value<'_>>::new();
    hints.insert("category", zbus::zvariant::Value::from("device.added"));
    if !lasting {
        hints.insert("transient", zbus::zvariant::Value::from(true));
    }
    if actions.first() == Some(&"unlock") {
        hints.insert("resident", zbus::zvariant::Value::from(true));
    }
    let mut actions = actions.to_vec();
    if let ["open" | "mount" | "unlock", label, ..] = actions.as_slice() {
        actions.extend(["default", *label]);
    }
    proxy
        .call(
            "Notify",
            &(
                "Drives",
                0u32,
                "drive-removable-media",
                summary,
                body,
                actions,
                hints,
                -1i32,
            ),
        )
        .await
        .map_err(|_| tr("shell-the-notification-was-not-accepted").into())
}

async fn close(session: &zbus::Connection, id: u32) {
    if let Some(proxy) = notifications(session).await {
        let _ = proxy.call::<_, _, ()>("CloseNotification", &(id,)).await;
    }
}

async fn notifications(session: &zbus::Connection) -> Option<zbus::Proxy<'static>> {
    zbus::Proxy::new(
        session,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    )
    .await
    .ok()
}

/// Whether `path` names a UDisks2 block device object.
#[must_use]
pub fn block_object(path: &str) -> bool {
    let device = path
        .strip_prefix("/org/freedesktop/UDisks2/block_devices/")
        .unwrap_or_default();
    !device.is_empty()
        && device
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn unlock_dialog(
    path: &str,
    label: String,
    notification: u32,
    done: tokio::sync::mpsc::UnboundedSender<(u32, Option<Unlocked>)>,
) -> Result<(), String> {
    use tokio::io::AsyncBufReadExt;
    if !block_object(path) {
        return Err(tr("shell-unexpected-drive").into());
    }
    let program = std::env::var_os("ENZUI_SHELL_BIN_DIR")
        .map(|dir| PathBuf::from(dir).join("enzimos-drive-unlock"))
        .filter(|program| crate::native_helper::available(program))
        .ok_or_else(|| tr("shell-the-unlock-dialog-is-not-installed"))?;
    let mut child = tokio::process::Command::new(program)
        .args([path, label.as_str()])
        .env(crate::native_helper::CHILD_ROLE, "drive")
        .env("ENZUI_DRIVE_READY", "1")
        .process_group(0)
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .map_err(|_| tr("shell-the-unlock-dialog-could-not-start"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| tr("shell-the-unlock-dialog-could-not-start"))?;
    let backing = path.to_owned();
    tokio::spawn(async move {
        let _group = crate::native_helper::StartupGroup::new(child.id());
        let mut lines = tokio::io::BufReader::new(stdout).lines();
        if !matches!(tokio::time::timeout(std::time::Duration::from_secs(10),lines.next_line()).await,Ok(Ok(Some(line))) if line=="ready")
        {
            let _ = done.send((notification, None));
            return;
        }
        let unlocked = lines.next_line().await.ok().flatten().and_then(|line| {
            let (cleartext, mount) = line.split_once(' ')?;
            (block_object(cleartext) && openable(Path::new(mount))).then(|| Unlocked {
                backing,
                cleartext: cleartext.to_owned(),
                mount: PathBuf::from(mount),
                label,
            })
        });
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), child.wait()).await;
        let _ = done.send((notification, unlocked));
    });
    Ok(())
}

/// Unlocks through UDisks2 and returns the mounted cleartext object; secrets travel only over
/// D-Bus.
pub async fn unlock(path: &str, passphrase: &SecretText) -> Result<(String, PathBuf), String> {
    if !block_object(path) {
        return Err(tr("shell-unexpected-drive").into());
    }
    let system = zbus::Connection::system()
        .await
        .map_err(|_| tr("shell-no-system-bus"))?;
    let encrypted = zbus::Proxy::new(&system, UDISKS, path.to_owned(), ENCRYPTED)
        .await
        .map_err(|_| tr("shell-the-drive-went-away"))?;
    let cleartext: OwnedObjectPath = encrypted
        .call("Unlock", &(passphrase.expose_secret(), options()))
        .await
        .map_err(|error| {
            let text = error.to_string();
            if text.contains("Failed to activate")
                || text.contains("No key available")
                || text.contains("passphrase")
            {
                tr("shell-that-passphrase-is-not-right").to_owned()
            } else {
                udisks_error(&error)
            }
        })?;
    match mount(&system, cleartext.as_str()).await {
        Ok(mount) => Ok((cleartext.to_string(), mount)),
        Err(error) => {
            let _ = encrypted.call::<_, _, ()>("Lock", &(options(),)).await;
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::{ObjectPath, Value};

    #[test]
    fn a_running_unmount_covers_every_partition_of_its_drive() {
        fn object(path: &str) -> Value<'_> {
            Value::from(ObjectPath::try_from(path).unwrap())
        }
        fn entry(
            path: &str,
            interface: &str,
            properties: Vec<(&str, Value<'_>)>,
        ) -> (OwnedObjectPath, Interfaces) {
            let properties = properties
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value.try_to_owned().unwrap()))
                .collect();
            (
                OwnedObjectPath::try_from(path).unwrap(),
                HashMap::from([(interface.to_owned(), properties)]),
            )
        }
        let objects = HashMap::from([
            entry("/b/sdb1", BLOCK, vec![("Drive", object("/d/stick"))]),
            entry("/b/sdb2", BLOCK, vec![("Drive", object("/d/stick"))]),
            entry(
                "/b/dm0",
                BLOCK,
                vec![("CryptoBackingDevice", object("/b/sdb2"))],
            ),
            entry("/b/sdc1", BLOCK, vec![("Drive", object("/d/other"))]),
            entry(
                "/j/1",
                JOB,
                vec![
                    ("Operation", Value::from("filesystem-unmount")),
                    (
                        "Objects",
                        Value::from(vec![ObjectPath::try_from("/b/sdb1").unwrap()]),
                    ),
                ],
            ),
        ]);
        let ejecting = ejecting_drives(&objects);
        let busy = |path| ejecting.contains(&drive_of(&objects, path));
        assert!(busy("/b/sdb1") && busy("/b/sdb2") && busy("/b/dm0"));
        assert!(!busy("/b/sdc1"));
    }
}
