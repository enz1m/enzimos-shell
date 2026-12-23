//! The icons running apps publish through the status notifier protocol, and the menus behind them.

use enzui_core::menu_model::{CheckState, EntryId, MenuEntryModel, MenuModel};
use iced::futures::{SinkExt as _, StreamExt as _};
use iced::widget::image::Handle;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use zbus::zvariant::{OwnedValue, Value};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
const MOST: usize = 24;
const PER_OWNER: usize = 4;
const ANSWER: Duration = Duration::from_secs(2);
/// Signals come in bursts; one read after this long answers all of them.
const SETTLE: Duration = Duration::from_millis(150);
const PIXELS: u32 = 1024;
const PICTURE_BYTES: usize = 256 * 1024;
const ROWS: usize = 200;
const DEPTH: usize = 4;
const LABEL: usize = 120;
const EDGE: u32 = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Active,
    Passive,
    Attention,
}

/// A picture an app sent, drawn so that it can be seen on a light and on a dark surface.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    light: Handle,
    dark: Handle,
}

impl Picture {
    pub fn on(&self, dark: bool) -> &Handle {
        if dark { &self.dark } else { &self.light }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Icon {
    /// The file of the icon the app has in the launcher.
    Launcher(PathBuf),
    /// What the app published, when its launcher entry is not known.
    Published(Picture),
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub key: String,
    pub name: String,
    /// What the app says about this icon beyond its name.
    pub detail: String,
    pub status: Status,
    pub icon: Icon,
    pub has_menu: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Menu {
    pub rows: MenuModel,
    /// By row; row ids are unique across a menu and its submenus.
    pub pictures: HashMap<EntryId, Picture>,
}

#[derive(Clone, Debug)]
pub enum Event {
    Ready(UnboundedSender<Command>),
    Changed(Item),
    Gone(String),
    /// An open menu's rows, or nothing when the app does not answer.
    Menu(String, Option<Arc<Menu>>),
}

#[derive(Clone, Debug)]
pub enum Command {
    /// Reads an item's menu, and again whenever it changes, until it is closed.
    Open(String),
    /// Tells the app that a submenu is about to show.
    Submenu(String, EntryId),
    Close,
    Choose(String, EntryId),
    Activate(String),
}

enum Inner {
    Register(String, String),
    Read(String, Answer),
    Retry(String),
    Left(String),
    Menu(String, Option<Arc<Menu>>),
}

enum Answer {
    Item(Box<Item>, Option<String>),
    /// The app is too busy to answer.
    Late,
    Gone,
}

#[derive(Default, PartialEq)]
enum Reading {
    #[default]
    Idle,
    Busy,
    /// Changed while it was being read.
    Stale,
}

impl Reading {
    /// Whether a read has to start.
    fn begin(&mut self) -> bool {
        let idle = *self == Self::Idle;
        *self = if idle { Self::Busy } else { Self::Stale };
        idle
    }
    /// Whether to read again.
    fn end(&mut self) -> bool {
        std::mem::take(self) == Self::Stale
    }
}

struct Entry {
    owner: String,
    path: String,
    menu: Option<String>,
    shown: Option<Item>,
    reading: Reading,
    menu_reading: Reading,
    /// How many reads in a row the app was too busy to answer.
    late: u32,
}

type Names = Arc<Mutex<Vec<String>>>;

struct Watcher(UnboundedSender<Inner>, Names);

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    async fn register_status_notifier_item(
        &self,
        service: &str,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> zbus::fdo::Result<()> {
        let sender = header
            .sender()
            .ok_or_else(|| zbus::fdo::Error::AccessDenied("missing caller".into()))?;
        if service.len() > 512 {
            return Err(zbus::fdo::Error::InvalidArgs("too long".into()));
        }
        let (name, path) = address(service);
        // KDE apps give each icon a connection of its own and register it from another one.
        let owner = match name {
            Some(name) => owner_of(bus, name).await,
            None => None,
        };
        let owner = owner.unwrap_or_else(|| sender.to_string());
        let _ = self.0.send(Inner::Register(owner, path));
        Ok(())
    }

    fn register_status_notifier_host(&self, _service: &str) {}

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.1
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }

    #[zbus(signal)]
    async fn status_notifier_item_registered(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_item_unregistered(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;
}

/// Apps register a path, a bus name or both joined.
fn address(service: &str) -> (Option<&str>, String) {
    let (name, path) = service.split_once('/').map_or_else(
        || (service, "/StatusNotifierItem".to_owned()),
        |(name, path)| (name, format!("/{path}")),
    );
    (Some(name).filter(|name| !name.is_empty()), path)
}

/// The connection that holds `name` now.
async fn owner_of(bus: &zbus::Connection, name: &str) -> Option<String> {
    let dbus = zbus::fdo::DBusProxy::new(bus).await.ok()?;
    let owner = dbus.get_name_owner(name.try_into().ok()?).await.ok()?;
    Some(owner.to_string())
}

/// Whether the sandboxed app `id` shows an icon here now.
pub async fn shows_icon_of(bus: &zbus::Connection, id: &str) -> bool {
    let items = async {
        let watcher = zbus::Proxy::new(bus, WATCHER, WATCHER_PATH, WATCHER)
            .await
            .ok()?;
        let items: Vec<String> = watcher
            .get_property("RegisteredStatusNotifierItems")
            .await
            .ok()?;
        Some(items)
    };
    for item in items.await.unwrap_or_default() {
        let (Some(owner), path) = address(&item) else {
            continue;
        };
        if !of_sandbox(bus, owner, id).await {
            continue;
        }
        let status = bus.call_method(
            Some(owner),
            path,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(ITEM, "Status"),
        );
        match tokio::time::timeout(ANSWER, status).await {
            Ok(Ok(reply)) => {
                let status = reply.body().deserialize::<OwnedValue>();
                if status.is_ok_and(|status| *status != Value::from("Passive")) {
                    return true;
                }
            }
            Ok(Err(_)) => {}
            // An app that is busy keeps its icon.
            Err(_) => return true,
        }
    }
    false
}

/// Whether the connection `owner` belongs to the sandbox of `id`.
async fn of_sandbox(bus: &zbus::Connection, owner: &str, id: &str) -> bool {
    let pid = async {
        let dbus = zbus::fdo::DBusProxy::new(bus).await.ok()?;
        let owner = owner.try_into().ok()?;
        dbus.get_connection_unix_process_id(owner).await.ok()
    };
    let Some(pid) = pid.await else {
        return false;
    };
    let cgroup = tokio::fs::read_to_string(format!("/proc/{pid}/cgroup")).await;
    crate::window_feed::unit_of(&cgroup.unwrap_or_default())
        .is_some_and(|(unit, app)| unit.starts_with("app-flatpak-") && app == id)
}

type Output = iced::futures::channel::mpsc::Sender<Event>;

pub fn subscription() -> iced::Subscription<Event> {
    iced::Subscription::run(|| {
        iced::stream::channel(64, async |mut output: Output| {
            if let Err(error) = Host::run(&mut output).await {
                eprintln!("enzimos-shell: app icons: {error}");
            }
            std::future::pending::<()>().await;
        })
    })
}

struct Host {
    bus: zbus::Connection,
    inner: UnboundedSender<Inner>,
    names: Names,
    items: HashMap<String, Entry>,
    open: Option<String>,
}

impl Host {
    async fn run(output: &mut Output) -> zbus::Result<()> {
        let bus = zbus::connection::Builder::session()?
            .method_timeout(ANSWER)
            .build()
            .await?;
        let (inner, mut inbox) = unbounded_channel();
        let (commands, mut orders) = unbounded_channel();
        let names = Names::default();
        bus.object_server()
            .at(WATCHER_PATH, Watcher(inner.clone(), Arc::clone(&names)))
            .await?;
        let signals = |interface: &'static str| -> zbus::Result<zbus::MatchRule<'static>> {
            Ok(zbus::MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .interface(interface)?
                .build())
        };
        let mut changes =
            zbus::MessageStream::for_match_rule(signals(ITEM)?, &bus, Some(256)).await?;
        let mut menus =
            zbus::MessageStream::for_match_rule(signals(MENU)?, &bus, Some(256)).await?;
        bus.request_name_with_flags(WATCHER, zbus::fdo::RequestNameFlags::DoNotQueue.into())
            .await?;
        let _ = output.send(Event::Ready(commands)).await;
        let mut host = Self {
            bus,
            inner,
            names,
            items: HashMap::new(),
            open: None,
        };
        loop {
            let event = tokio::select! {
                Some(message) = inbox.recv() => host.receive(message).await,
                Some(Ok(message)) = changes.next() => {
                    if let Some((key, _)) = host.sent_by(&message, |entry| Some(&entry.path)) {
                        host.refresh(&key);
                    }
                    None
                }
                Some(Ok(message)) = menus.next() => {
                    if let Some((key, _)) = host.sent_by(&message, |entry| entry.menu.as_ref())
                        && host.open.as_ref() == Some(&key)
                    {
                        host.read_menu(&key, SETTLE, None);
                    }
                    None
                }
                Some(order) = orders.recv() => {
                    host.obey(order);
                    None
                }
            };
            if let Some(event) = event {
                let _ = output.send(event).await;
            }
        }
    }

    fn sent_by(
        &self,
        message: &zbus::Message,
        path: impl Fn(&Entry) -> Option<&String>,
    ) -> Option<(String, &Entry)> {
        let header = message.header();
        let (sender, at) = (header.sender()?, header.path()?);
        self.items
            .iter()
            .find(|(_, entry)| {
                entry.owner == sender.as_str() && path(entry).is_some_and(|p| p == at.as_str())
            })
            .map(|(key, entry)| (key.clone(), entry))
    }

    async fn receive(&mut self, message: Inner) -> Option<Event> {
        match message {
            Inner::Register(owner, path) => {
                let key = format!("{owner}{path}");
                if !self.items.contains_key(&key) {
                    let own = self.items.values().filter(|e| e.owner == owner).count();
                    if self.items.len() >= MOST || own >= PER_OWNER {
                        return None;
                    }
                    if own == 0 {
                        self.watch(owner.clone());
                    }
                    self.items.insert(
                        key.clone(),
                        Entry {
                            owner,
                            path,
                            menu: None,
                            shown: None,
                            reading: Reading::Idle,
                            menu_reading: Reading::Idle,
                            late: 0,
                        },
                    );
                    self.announce(&key, true).await;
                }
                self.refresh(&key);
                None
            }
            Inner::Read(key, read) => {
                let entry = self.items.get_mut(&key)?;
                let again = entry.reading.end();
                let changed = match read {
                    Answer::Item(item, menu) => {
                        entry.late = 0;
                        entry.menu = menu;
                        (entry.shown.as_ref() != Some(&item)).then(|| {
                            entry.shown = Some((*item).clone());
                            Event::Changed(*item)
                        })
                    }
                    Answer::Late => {
                        let wait = Duration::from_secs(1 << entry.late.min(5));
                        entry.late += 1;
                        let (inner, key) = (self.inner.clone(), key.clone());
                        tokio::spawn(async move {
                            tokio::time::sleep(wait).await;
                            let _ = inner.send(Inner::Retry(key));
                        });
                        None
                    }
                    Answer::Gone => return self.remove(key).await,
                };
                if again {
                    self.refresh(&key);
                }
                changed
            }
            Inner::Retry(key) => {
                self.refresh(&key);
                None
            }
            Inner::Left(owner) => {
                let gone: Vec<_> = self
                    .items
                    .iter()
                    .filter(|(_, entry)| entry.owner == owner)
                    .map(|(key, _)| key.clone())
                    .collect();
                for key in gone {
                    let _ = self.inner.send(Inner::Read(key, Answer::Gone));
                }
                None
            }
            Inner::Menu(key, menu) => {
                let again = self.items.get_mut(&key)?.menu_reading.end();
                if self.open.as_ref() != Some(&key) {
                    return None;
                }
                if again {
                    self.read_menu(&key, SETTLE, None);
                }
                Some(Event::Menu(key, menu))
            }
        }
    }

    fn obey(&mut self, order: Command) {
        match order {
            Command::Open(key) => {
                self.read_menu(&key, Duration::ZERO, Some(0));
                self.open = Some(key);
            }
            Command::Submenu(key, row) => {
                if let Ok(row) = row.as_str().parse() {
                    self.read_menu(&key, Duration::ZERO, Some(row));
                }
            }
            Command::Close => self.open = None,
            Command::Choose(key, row) => {
                if let Some(entry) = self.items.get(&key)
                    && let Some(menu) = entry.menu.clone()
                    && let Ok(row) = row.as_str().parse::<i32>()
                {
                    let (bus, owner) = (self.bus.clone(), entry.owner.clone());
                    tokio::spawn(async move {
                        let event = (row, "clicked", Value::from(0_i32), 0_u32);
                        let _ = bus
                            .call_method(Some(owner), menu, Some(MENU), "Event", &event)
                            .await;
                    });
                }
            }
            Command::Activate(key) => {
                if let Some(entry) = self.items.get(&key) {
                    let (bus, owner, path) =
                        (self.bus.clone(), entry.owner.clone(), entry.path.clone());
                    tokio::spawn(async move {
                        let _ = bus
                            .call_method(Some(owner), path, Some(ITEM), "Activate", &(0_i32, 0_i32))
                            .await;
                    });
                }
            }
        }
    }

    async fn remove(&mut self, key: String) -> Option<Event> {
        self.items.remove(&key)?;
        self.announce(&key, false).await;
        if self.open.as_ref() == Some(&key) {
            self.open = None;
        }
        Some(Event::Gone(key))
    }

    async fn announce(&self, key: &str, here: bool) {
        {
            let mut names = self.names.lock().unwrap_or_else(PoisonError::into_inner);
            names.retain(|name| name != key);
            if here {
                names.push(key.to_owned());
            }
        }
        if let Ok(face) = self
            .bus
            .object_server()
            .interface::<_, Watcher>(WATCHER_PATH)
            .await
        {
            let emitter = face.signal_emitter();
            let _ = if here {
                Watcher::status_notifier_item_registered(emitter, key).await
            } else {
                Watcher::status_notifier_item_unregistered(emitter, key).await
            };
        }
    }

    /// Reports when `owner` leaves the bus.
    fn watch(&self, owner: String) {
        let (bus, inner) = (self.bus.clone(), self.inner.clone());
        tokio::spawn(async move {
            let left = async {
                let dbus = zbus::fdo::DBusProxy::new(&bus).await?;
                let mut changes = dbus
                    .receive_name_owner_changed_with_args(&[(0, owner.as_str())])
                    .await?;
                if dbus.name_has_owner(owner.as_str().try_into()?).await? {
                    changes.next().await;
                }
                zbus::Result::Ok(())
            };
            let _ = left.await;
            let _ = inner.send(Inner::Left(owner));
        });
    }

    fn refresh(&mut self, key: &str) {
        let Some(entry) = self.items.get_mut(key) else {
            return;
        };
        if !entry.reading.begin() {
            return;
        }
        let (bus, inner) = (self.bus.clone(), self.inner.clone());
        let (owner, path, key) = (entry.owner.clone(), entry.path.clone(), key.to_owned());
        tokio::spawn(async move {
            tokio::time::sleep(SETTLE).await;
            let read = read(&bus, &owner, &path, &key).await;
            let _ = inner.send(Inner::Read(key, read));
        });
    }

    /// Reads the whole menu, after telling the app that the row `about` is about to show.
    fn read_menu(&mut self, key: &str, wait: Duration, about: Option<i32>) {
        let Some(entry) = self.items.get_mut(key) else {
            return;
        };
        let Some(menu) = entry.menu.clone().filter(|_| entry.menu_reading.begin()) else {
            return;
        };
        let (bus, inner) = (self.bus.clone(), self.inner.clone());
        let (owner, key) = (entry.owner.clone(), key.to_owned());
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            if let Some(row) = about {
                let _ = bus
                    .call_method(
                        Some(owner.as_str()),
                        menu.as_str(),
                        Some(MENU),
                        "AboutToShow",
                        &row,
                    )
                    .await;
            }
            let everything = (0_i32, -1_i32, Vec::<String>::new());
            let reply = bus
                .call_method(
                    Some(owner.as_str()),
                    menu.as_str(),
                    Some(MENU),
                    "GetLayout",
                    &everything,
                )
                .await;
            let menu = match reply {
                Ok(reply) => tokio::task::spawn_blocking(move || layout(&reply))
                    .await
                    .ok()
                    .flatten(),
                Err(_) => None,
            };
            let _ = inner.send(Inner::Menu(key, menu.map(Arc::new)));
        });
    }
}

fn clip(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(LABEL)
        .collect()
}

fn text(map: &HashMap<String, OwnedValue>, key: &str) -> String {
    map.get(key)
        .and_then(|v| v.downcast_ref::<zbus::zvariant::Str<'_>>().ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

/// The tooltip of an item, or its title when it has none, unless that only repeats `name`.
fn detail(map: &HashMap<String, OwnedValue>, name: &str) -> String {
    type ToolTip = (String, Vec<(i32, i32, Vec<u8>)>, String, String);
    let (title, body) = map
        .get("ToolTip")
        .and_then(|tip| tip.try_clone().ok())
        .and_then(|tip| ToolTip::try_from(tip).ok())
        .map_or_else(Default::default, |(_, _, title, body)| (title, body));
    let mut parts = Vec::new();
    for part in [title, body, text(map, "Title")] {
        let part = without_markup(&part);
        if part.is_empty() || part == name || parts.contains(&part) {
            continue;
        }
        parts.push(part);
        if parts.len() == 2 {
            break;
        }
    }
    clip(&parts.join(" · "))
}

/// One line of the text in a tooltip, which may hold simple HTML.
fn without_markup(tip: &str) -> String {
    let mut parts = tip.split('<');
    let mut text = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        match part.split_once('>') {
            Some((tag, after))
                if tag.starts_with(|c: char| c == '/' || c.is_ascii_alphabetic()) =>
            {
                text.push(' ');
                text.push_str(after);
            }
            _ => {
                text.push('<');
                text.push_str(part);
            }
        }
    }
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    line.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

async fn read(bus: &zbus::Connection, owner: &str, path: &str, key: &str) -> Answer {
    match try_read(bus, owner, path, key).await {
        Ok((item, menu)) => Answer::Item(Box::new(item), menu),
        Err(zbus::Error::InputOutput(_)) => Answer::Late,
        Err(_) => Answer::Gone,
    }
}

async fn try_read(
    bus: &zbus::Connection,
    owner: &str,
    path: &str,
    key: &str,
) -> zbus::Result<(Item, Option<String>)> {
    let pid = zbus::fdo::DBusProxy::new(bus)
        .await?
        .get_connection_unix_process_id(owner.try_into()?)
        .await?;
    let reply = bus
        .call_method(
            Some(owner),
            path,
            Some("org.freedesktop.DBus.Properties"),
            "GetAll",
            &ITEM,
        )
        .await?;
    let map: HashMap<String, OwnedValue> = reply.body().deserialize()?;
    let status = match text(&map, "Status").as_str() {
        "Passive" => Status::Passive,
        "NeedsAttention" => Status::Attention,
        _ => Status::Active,
    };
    let menu = map
        .get("Menu")
        .and_then(|v| v.downcast_ref::<zbus::zvariant::ObjectPath<'_>>().ok())
        .map(|p| p.to_string())
        .filter(|p| p != "/NO_DBUSMENU" && p != "/");
    let (name, detail, icon) = tokio::task::spawn_blocking(move || {
        let (name, icon) = launcher(pid, &text(&map, "Id"));
        let icon = icon
            .map(Icon::Launcher)
            .or_else(|| published(&map).map(|raw| Icon::Published(prepare(&raw))))
            .unwrap_or(Icon::Unknown);
        let name = name
            .into_iter()
            .chain([text(&map, "Title"), program(pid), text(&map, "Id")])
            .map(|name| clip(name.trim()))
            .find(|name| !name.is_empty())
            .unwrap_or_else(|| crate::i18n::tr("shell-an-app").into());
        let detail = detail(&map, &name);
        (name, detail, icon)
    })
    .await
    .map_err(|error| zbus::Error::Failure(error.to_string()))?;
    let item = Item {
        key: key.to_owned(),
        name,
        detail,
        status,
        icon,
        has_menu: menu.is_some(),
    };
    Ok((item, menu))
}

fn program(pid: u32) -> String {
    std::fs::read_link(format!("/proc/{pid}/exe"))
        .ok()
        .and_then(|path| Some(path.file_name()?.to_str()?.to_owned()))
        .unwrap_or_default()
}

/// The name and icon an app has in the launcher.
fn launcher(pid: u32, claimed: &str) -> (Option<String>, Option<PathBuf>) {
    let cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
    let unit = crate::window_feed::unit_of(&cgroup);
    // A sandboxed app reaches the bus through a proxy in its own unit, whose program says nothing.
    if let Some((_, id)) = unit
        .as_ref()
        .filter(|(unit, _)| unit.starts_with("app-flatpak-"))
    {
        let (name, icon) = crate::app_icons::identity(id);
        return (name.or_else(|| Some(id.clone())), icon);
    }
    let known = |id: &str| Some(crate::app_icons::identity(id)).filter(|(name, _)| name.is_some());
    known(claimed)
        .or_else(|| {
            let mut exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
            // An interpreter has a launcher entry of its own, so the script is what counts.
            if exe.file_name()?.to_string_lossy().starts_with("python") {
                let line = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
                let script = line.split(|byte| *byte == 0).nth(1)?;
                exe = PathBuf::from(std::str::from_utf8(script).ok()?);
            }
            let (name, icon, _) = crate::search::catalogue::app_for_executable(&exe)?;
            Some((Some(name), icon))
        })
        // Last, because a program started from another app shares that app's unit.
        .or_else(|| known(&unit?.1))
        .or_else(|| {
            crate::window_feed::launched_app_ids(&cgroup)
                .iter()
                .find_map(|id| known(id))
        })
        .unwrap_or_default()
}

fn published(map: &HashMap<String, OwnedValue>) -> Option<raster::RgbaImage> {
    pixmap(map).or_else(|| named(&text(map, "IconName"), &text(map, "IconThemePath")))
}

fn pixmap(map: &HashMap<String, OwnedValue>) -> Option<raster::RgbaImage> {
    let Value::Array(list) = &**map.get("IconPixmap")? else {
        return None;
    };
    let mut best: Option<(u32, u32, &zbus::zvariant::Array<'_>)> = None;
    for picture in list.iter() {
        let Value::Structure(picture) = picture else {
            continue;
        };
        let [Value::I32(width), Value::I32(height), Value::Array(bytes)] = picture.fields() else {
            continue;
        };
        let (Ok(width), Ok(height)) = (u32::try_from(*width), u32::try_from(*height)) else {
            continue;
        };
        if !(1..=PIXELS).contains(&width)
            || !(1..=PIXELS).contains(&height)
            || bytes.len() != (width * height * 4) as usize
        {
            continue;
        }
        let better = best.is_none_or(|(known, ..)| {
            if known >= EDGE {
                (EDGE..known).contains(&width)
            } else {
                width > known
            }
        });
        if better {
            best = Some((width, height, bytes));
        }
    }
    let (width, height, bytes) = best?;
    let mut bytes = Vec::<u8>::try_from(bytes.try_clone().ok()?).ok()?;
    for pixel in bytes.as_chunks_mut::<4>().0 {
        pixel.rotate_left(1);
    }
    raster::RgbaImage::from_raw(width, height, bytes)
}

fn named(name: &str, folder: &str) -> Option<raster::RgbaImage> {
    if name.is_empty() {
        return None;
    }
    let own = || {
        let root = Path::new(folder);
        if !root.is_absolute() || name.contains('/') {
            return None;
        }
        let sizes = std::fs::read_dir(root.join("hicolor"))
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .take(64)
            .flat_map(|size| ["apps", "status"].map(|kind| size.path().join(kind)));
        std::iter::once(root.to_owned())
            .chain(sizes)
            .flat_map(|folder| ["svg", "png"].map(|kind| folder.join(format!("{name}.{kind}"))))
            .find(|path| path.is_file())
    };
    let path = own().or_else(|| crate::icon_theme::lookup(name, 32))?;
    if std::fs::metadata(&path).ok()?.len() > 4 * 1024 * 1024 {
        return None;
    }
    crate::app_icons::draw(&path, EDGE)
}

/// Fits the drawn part of a picture into a square, and gives artwork that would disappear on
/// a light or a dark surface that surface's ink.
fn prepare(raw: &raster::RgbaImage) -> Picture {
    let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, pixel) in raw.enumerate_pixels() {
        if pixel[3] > 12 {
            (left, top) = (left.min(x), top.min(y));
            (right, bottom) = (right.max(x), bottom.max(y));
        }
    }
    let mut square = raster::RgbaImage::new(EDGE, EDGE);
    if left <= right {
        let (width, height) = (right - left + 1, bottom - top + 1);
        let scale = EDGE as f32 / width.max(height) as f32;
        let side = |length: u32| ((length as f32 * scale).round() as u32).clamp(1, EDGE);
        let (width_fit, height_fit) = (side(width), side(height));
        let fitted = raster::imageops::resize(
            &raster::imageops::crop_imm(raw, left, top, width, height).to_image(),
            width_fit,
            height_fit,
            raster::imageops::FilterType::Triangle,
        );
        raster::imageops::overlay(
            &mut square,
            &fitted,
            i64::from((EDGE - width_fit) / 2),
            i64::from((EDGE - height_fit) / 2),
        );
    }
    let ink = Ink::of(&square);
    // White artwork often carries a dark outline, which would fill it with a single ink.
    if ink.outlined {
        for pixel in square.pixels_mut() {
            pixel[3] = (f32::from(pixel[3]) * light(*pixel)) as u8;
        }
    }
    let paint = |dark: bool| {
        let mut out = square.clone();
        if ink.single
            || if dark {
                ink.brightest < 0.2
            } else {
                ink.darkest > 0.85
            }
        {
            let [red, green, blue] = if dark { [236, 238, 241] } else { [40, 43, 48] };
            for pixel in out.pixels_mut() {
                *pixel = raster::Rgba([red, green, blue, pixel[3]]);
            }
        }
        Handle::from_rgba(EDGE, EDGE, out.into_raw())
    };
    Picture {
        light: paint(false),
        dark: paint(true),
    }
}

struct Ink {
    single: bool,
    outlined: bool,
    brightest: f32,
    darkest: f32,
}

impl Ink {
    fn of(picture: &raster::RgbaImage) -> Self {
        let (mut count, mut coloured, mut bright, mut sum, mut squares) =
            (0.0_f32, 0.0, 0.0, 0.0, 0.0);
        let (mut brightest, mut darkest) = (0.0_f32, 1.0_f32);
        for pixel in picture.pixels().filter(|pixel| pixel[3] > 160) {
            let [red, green, blue, _] = pixel.0;
            let level = light(*pixel);
            count += 1.0;
            coloured += f32::from(red.max(green).max(blue) - red.min(green).min(blue) > 40);
            bright += f32::from(level > 0.75);
            sum += level;
            squares += level * level;
            brightest = brightest.max(level);
            darkest = darkest.min(level);
        }
        let mean = sum / count.max(1.0);
        let spread = (squares / count.max(1.0) - mean * mean).max(0.0).sqrt();
        let plain = coloured < count * 0.03;
        let outlined = plain && spread >= 0.14 && bright > count * 0.6;
        Self {
            single: outlined || plain && spread < 0.14 && brightest - darkest < 0.5,
            outlined,
            brightest,
            darkest,
        }
    }
}

fn light(pixel: raster::Rgba<u8>) -> f32 {
    let [red, green, blue, _] = pixel.0.map(f32::from);
    (0.299 * red + 0.587 * green + 0.114 * blue) / 255.0
}

fn layout(reply: &zbus::Message) -> Option<Menu> {
    type Row = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);
    let body = reply.body();
    let (_, (_, _, children)): (u32, Row) = body.deserialize().ok()?;
    let mut pictures = HashMap::new();
    let mut left = ROWS;
    let rows = rows(
        children.iter().map(|v| &**v),
        &mut left,
        DEPTH,
        &mut pictures,
    );
    Some(Menu { rows, pictures })
}

fn rows<'a>(
    children: impl Iterator<Item = &'a Value<'a>>,
    left: &mut usize,
    depth: usize,
    pictures: &mut HashMap<EntryId, Picture>,
) -> MenuModel {
    let mut entries: Vec<MenuEntryModel> = Vec::new();
    let mut below = Vec::new();
    let mut line = false;
    for child in children {
        let child = if let Value::Value(inner) = child {
            inner
        } else {
            child
        };
        let Value::Structure(child) = child else {
            continue;
        };
        let [Value::I32(id), Value::Dict(properties), Value::Array(more)] = child.fields() else {
            continue;
        };
        if *left == 0 {
            break;
        }
        *left -= 1;
        let get = |name: &str| {
            properties.iter().find_map(|(key, value)| match key {
                Value::Str(key) if key.as_str() == name => Some(match value {
                    Value::Value(value) => &**value,
                    value => value,
                }),
                _ => None,
            })
        };
        let string = |name: &str| match get(name) {
            Some(Value::Str(text)) => text.as_str(),
            _ => "",
        };
        if matches!(get("visible"), Some(Value::Bool(false))) {
            continue;
        }
        if string("type") == "separator" {
            line = !entries.is_empty();
            continue;
        }
        if std::mem::take(&mut line) {
            entries.push(MenuEntryModel::separator(format!("line-{id}")));
        }
        let key = EntryId::new(id.to_string());
        let label = plain(string("label"));
        let mut entry = if string("children-display") == "submenu" && depth > 0 {
            below.push((key.clone(), rows(more.iter(), left, depth - 1, pictures)));
            MenuEntryModel::submenu(key.clone(), label)
        } else {
            MenuEntryModel::command(key.clone(), label)
        }
        .enabled(!matches!(get("enabled"), Some(Value::Bool(false))));
        let toggle = string("toggle-type");
        if !toggle.is_empty() {
            let on = matches!(get("toggle-state"), Some(Value::I32(1)));
            entry = entry
                .check(if on {
                    CheckState::Checked
                } else {
                    CheckState::Unchecked
                })
                .radio(toggle == "radio");
        }
        let picture = match get("icon-data") {
            Some(Value::Array(bytes)) if (1..=PICTURE_BYTES).contains(&bytes.len()) => bytes
                .try_clone()
                .ok()
                .and_then(|bytes| Vec::<u8>::try_from(bytes).ok())
                .and_then(|bytes| decode(&bytes)),
            _ => named(string("icon-name"), ""),
        };
        if let Some(picture) = picture {
            pictures.insert(key, prepare(&picture));
        }
        entries.push(entry);
    }
    below
        .into_iter()
        .fold(MenuModel::new(entries), |model, (key, rows)| {
            model.with_submenu(key, rows)
        })
}

fn decode(bytes: &[u8]) -> Option<raster::RgbaImage> {
    let mut reader = raster::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = raster::Limits::default();
    limits.max_image_width = Some(PIXELS);
    limits.max_image_height = Some(PIXELS);
    reader.limits(limits);
    Some(reader.decode().ok()?.into_rgba8())
}

/// A label without its access key mark: `_File` is "File" and `a__b` is "a_b".
///
/// A label has one mark at most. Qt does not double the other underscores, so when there are more
/// and the first is inside a word, they all belong to the text.
fn plain(label: &str) -> String {
    let label = label.replace("__", "\0");
    let marked = match label.split_once('_') {
        Some((before, after))
            if !after.contains('_') || !before.ends_with(char::is_alphanumeric) =>
        {
            format!("{before}{after}")
        }
        _ => label,
    };
    clip(&marked.replace('\0', "_"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row<'a>(id: i32, properties: &[(&'a str, Value<'a>)], below: Vec<Value<'a>>) -> Value<'a> {
        let properties: HashMap<&str, Value<'_>> = properties
            .iter()
            .map(|(key, value)| (*key, value.try_clone().expect("no file descriptors")))
            .collect();
        Value::new((id, properties, below))
    }

    fn read(children: &[Value<'_>]) -> MenuModel {
        rows(children.iter(), &mut { ROWS }, DEPTH, &mut HashMap::new())
    }

    #[test]
    fn labels_lose_only_their_access_key() {
        for (sent, shown) in [
            ("_File", "File"),
            ("Sa_ve", "Save"),
            ("a__b", "a_b"),
            ("_Open my_file.txt", "Open my_file.txt"),
            ("my_backup_file.txt", "my_backup_file.txt"),
        ] {
            assert_eq!(plain(sent), shown);
        }
    }

    #[test]
    fn details_say_more_than_the_name() {
        let tip = |title: &str, body: &str| {
            let tip = ("", Vec::<(i32, i32, Vec<u8>)>::new(), title, body);
            let tip = Value::from(tip).try_to_owned().expect("no descriptors");
            HashMap::from([("ToolTip".to_owned(), tip)])
        };
        for (title, body, shown) in [
            ("Sync", "<b>Work</b><br/>Up to date", "Work Up to date"),
            ("Sync", "", ""),
            ("Tom &amp; Ann", "2 < 3\nunread", "Tom & Ann · 2 < 3 unread"),
        ] {
            assert_eq!(detail(&tip(title, body), "Sync"), shown);
        }
    }

    #[test]
    fn icons_register_by_path_name_or_both() {
        for (service, name, path) in [
            ("/org/ayatana/Item/a", None, "/org/ayatana/Item/a"),
            (":1.73", Some(":1.73"), "/StatusNotifierItem"),
            ("org.app.Tray/Icon", Some("org.app.Tray"), "/Icon"),
        ] {
            assert_eq!(address(service), (name, path.to_owned()));
        }
    }

    #[test]
    fn menus_keep_what_can_be_chosen_and_stay_bounded() {
        let menu = read(&[
            row(1, &[("type", "separator".into())], vec![]),
            row(2, &[("label", "_Open a__b".into())], vec![]),
            row(3, &[("visible", false.into())], vec![]),
            row(4, &[("type", "separator".into())], vec![]),
            row(5, &[("type", "separator".into())], vec![]),
            row(
                6,
                &[
                    ("label", "Status".into()),
                    ("children-display", "submenu".into()),
                ],
                vec![row(
                    7,
                    &[
                        ("label", "Away".into()),
                        ("toggle-type", "radio".into()),
                        ("toggle-state", 1_i32.into()),
                        ("enabled", false.into()),
                    ],
                    vec![],
                )],
            ),
            row(8, &[("type", "separator".into())], vec![]),
        ]);
        let labels: Vec<_> = menu.entries().iter().map(MenuEntryModel::label).collect();
        assert_eq!(labels, ["Open a_b", "", "Status"]);
        let away = &menu
            .submenu(&EntryId::new("6"))
            .expect("a submenu")
            .entries()[0];
        assert!(away.is_radio() && away.check_state().is_checked() && !away.is_enabled());

        let long: Vec<_> = (0..5000)
            .map(|id| row(id, &[("label", "x".repeat(9000).into())], vec![]))
            .collect();
        let menu = read(&long);
        assert_eq!(menu.len(), ROWS);
        assert_eq!(menu.entries()[0].label().len(), LABEL);

        let deep = (0..50).fold(row(0, &[], vec![]), |below, id| {
            row(id, &[("children-display", "submenu".into())], vec![below])
        });
        let mut level = &read(&[deep]);
        let mut depth = 0;
        while let Some(below) = level
            .entries()
            .first()
            .and_then(|entry| level.submenu(entry.id()))
        {
            level = below;
            depth += 1;
        }
        assert_eq!(depth, DEPTH);
    }

    #[test]
    fn published_icons_can_be_seen_on_light_and_dark() {
        let drawn = |picture: &Picture, dark: bool| {
            let Handle::Rgba { pixels, .. } = picture.on(dark) else {
                panic!("a drawn picture");
            };
            [pixels[0], pixels[1], pixels[2]]
        };
        let filled =
            |ink: [u8; 4]| prepare(&raster::RgbaImage::from_pixel(8, 8, raster::Rgba(ink)));
        for ink in [[20, 20, 22, 255], [245, 245, 245, 255], [10, 10, 60, 255]] {
            let picture = filled(ink);
            assert!(drawn(&picture, true)[0] > 200, "{ink:?} on dark");
        }
        assert!(drawn(&filled([245, 245, 245, 255]), false)[0] < 60);
        let red = filled([255, 0, 0, 255]);
        assert_eq!(drawn(&red, true), [255, 0, 0]);
        assert_eq!(drawn(&red, false), [255, 0, 0]);
    }
}
