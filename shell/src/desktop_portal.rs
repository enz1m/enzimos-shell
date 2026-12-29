//! enzimOS desktop portal backend.

use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tokio::sync::{mpsc, oneshot};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

mod access_peer;
mod phone_display;
pub mod renderer;
pub mod scan;

pub const BUS_NAME: &str = "org.freedesktop.impl.portal.desktop.enzui";
const PATH: &str = "/org/freedesktop/portal/desktop";

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Open,
    Save,
    SaveFiles,
}

/// One pattern of a filter: a shell glob such as `*.png`, or a MIME type
/// such as `image/png` or `image/*`.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum Pattern {
    Glob(String),
    Mime(String),
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    pub name: String,
    pub patterns: Vec<Pattern>,
}

impl Filter {
    /// Whether a file of this name (and MIME type) passes the filter.
    pub fn accepts(&self, name: &str, mime: Option<&str>) -> bool {
        self.patterns.iter().any(|pattern| match pattern {
            Pattern::Glob(glob) => glob_matches(&glob.to_lowercase(), &name.to_lowercase()),
            Pattern::Mime(wanted) => mime.is_some_and(|mime| match wanted.strip_suffix("/*") {
                Some(family) => mime.split('/').next() == Some(family),
                None => is_a(mime, wanted, subclasses()),
            }),
        })
    }
}

// shared-mime-info's parent types (`mime/subclasses` in every data folder):
// a filter for `text/plain` also offers `text/x-todo-txt`.
fn subclasses() -> &'static HashMap<String, Vec<String>> {
    static PARENTS: std::sync::OnceLock<HashMap<String, Vec<String>>> = std::sync::OnceLock::new();
    PARENTS.get_or_init(|| {
        let dirs = std::env::var_os("XDG_DATA_DIRS")
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        let mut parents: HashMap<String, Vec<String>> = HashMap::new();
        for dir in std::env::split_paths(&dirs)
            .filter(|d| d.is_absolute())
            .take(32)
        {
            let Ok(text) = std::fs::read_to_string(dir.join("mime/subclasses")) else {
                continue;
            };
            for line in text.lines().take(10_000) {
                if let Some((child, parent)) = line.split_once(' ') {
                    parents
                        .entry(child.to_owned())
                        .or_default()
                        .push(parent.to_owned());
                }
            }
        }
        parents
    })
}

fn is_a(mime: &str, wanted: &str, parents: &HashMap<String, Vec<String>>) -> bool {
    let mut seen = vec![mime.to_owned()];
    let mut at = 0;
    while at < seen.len() && seen.len() < 64 {
        let current = seen[at].clone();
        at += 1;
        // Every text type is also plain text (shared-mime-info spec).
        if current == wanted || (wanted == "text/plain" && current.starts_with("text/")) {
            return true;
        }
        for parent in parents.get(&current).into_iter().flatten() {
            if !seen.contains(parent) {
                seen.push(parent.clone());
            }
        }
    }
    false
}

// `*` and `?` shell globbing, the only syntax portal filters use.
fn glob_matches(glob: &str, name: &str) -> bool {
    let (glob, name): (Vec<char>, Vec<char>) = (glob.chars().collect(), name.chars().collect());
    let (mut g, mut n, mut star, mut mark) = (0, 0, None, 0);
    while n < name.len() {
        if g < glob.len() && (glob[g] == '?' || glob[g] == name[n]) {
            g += 1;
            n += 1;
        } else if g < glob.len() && glob[g] == '*' {
            star = Some(g);
            mark = n;
            g += 1;
        } else if let Some(at) = star {
            g = at + 1;
            mark += 1;
            n = mark;
        } else {
            return false;
        }
    }
    glob[g..].iter().all(|c| *c == '*')
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub id: u64,
    pub kind: Kind,
    pub app_id: String,
    pub parent: String,
    pub modal: bool,
    pub title: String,
    pub accept_label: Option<String>,
    pub multiple: bool,
    pub directory: bool,
    pub filters: Vec<Filter>,
    pub current_filter: Option<usize>,
    pub current_name: Option<String>,
    #[serde(with = "renderer::optional_path")]
    pub current_folder: Option<PathBuf>,
    #[serde(with = "renderer::optional_path")]
    pub current_file: Option<PathBuf>,
    /// SaveFiles: the names to save.
    pub files: Vec<String>,
    pub choices: Vec<FileChoice>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct FileChoice {
    pub id: String,
    pub label: String,
    pub options: Vec<(String, String)>,
    pub value: String,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Chosen {
        #[serde(with = "renderer::paths")]
        paths: Vec<PathBuf>,
        replace: bool,
        filter: Option<usize>,
        choices: Vec<(String, String)>,
    },
    Cancelled,
}

/// The frontend asking whether an app may do something.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum AccessText {
    Caller(String),
    Label(String),
    Background(String),
}

impl AccessText {
    pub fn text(&self) -> String {
        match self {
            Self::Caller(text) => text.clone(),
            Self::Label(key) => crate::i18n::current().text(key),
            Self::Background(name) => {
                tr!("shell-is-running-in-the-background", "arg0" => name.clone())
            }
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AccessRequest {
    pub id: u64,
    pub app_id: String,
    pub parent: String,
    pub modal: bool,
    pub title: AccessText,
    pub subtitle: AccessText,
    pub body: AccessText,
    pub grant_label: AccessText,
    pub deny_label: AccessText,
    /// Checkboxes the caller offers beside the decision.
    pub choices: Vec<AccessChoice>,
}

/// A yes/no option of an access request, such as remembering the decision.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AccessChoice {
    pub id: String,
    pub label: String,
    pub checked: bool,
}

/// The person's decision on an access request.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct AccessAnswer {
    pub granted: bool,
    /// The final state of each offered choice.
    pub choices: Vec<(String, bool)>,
}

impl From<bool> for AccessAnswer {
    fn from(granted: bool) -> Self {
        Self {
            granted,
            choices: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub enum Event {
    Scan(
        String,
        Option<(String, oneshot::Sender<scan::Answer>)>,
        Option<oneshot::Sender<()>>,
    ),
    Begin(Request, oneshot::Sender<Outcome>),
    Access(AccessRequest, oneshot::Sender<AccessAnswer>),
    Print(
        print_portal::DialogRequest,
        oneshot::Sender<print_portal::DialogAnswer>,
    ),
    Dialog(PortalDialog, oneshot::Sender<PortalDialogAnswer>),
    AppChoicesChanged(u64, Vec<ApplicationChoice>),
    Close(u64),
    Appearance {
        light: bool,
    },
}

fn text(options: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    options
        .get(key)
        .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
        .filter(|s| !s.is_empty())
}
fn flag(options: &HashMap<String, OwnedValue>, key: &str) -> bool {
    options
        .get(key)
        .and_then(|v| bool::try_from(v).ok())
        .unwrap_or(false)
}
// A path sent as a NUL-terminated byte string.
fn bytes_path(value: &OwnedValue) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut bytes = Vec::<u8>::try_from(value.try_clone().ok()?).ok()?;
    while bytes.last() == Some(&0) {
        bytes.pop();
    }
    let path = PathBuf::from(std::ffi::OsStr::from_bytes(&bytes));
    path.is_absolute().then_some(path)
}
fn filter_of(value: (String, Vec<(u32, String)>)) -> Filter {
    Filter {
        name: value.0,
        patterns: value
            .1
            .into_iter()
            .filter_map(|(kind, pattern)| match kind {
                0 => Some(Pattern::Glob(pattern)),
                1 => Some(Pattern::Mime(pattern)),
                _ => None,
            })
            .collect(),
    }
}

impl Request {
    pub fn parse(
        id: u64,
        kind: Kind,
        app_id: &str,
        title: &str,
        options: &HashMap<String, OwnedValue>,
    ) -> Self {
        let filters: Vec<Filter> = options
            .get("filters")
            .and_then(|v| Vec::<(String, Vec<(u32, String)>)>::try_from(v.try_clone().ok()?).ok())
            .unwrap_or_default()
            .into_iter()
            .map(filter_of)
            .collect();
        let current_filter = options
            .get("current_filter")
            .and_then(|v| <(String, Vec<(u32, String)>)>::try_from(v.try_clone().ok()?).ok())
            .map(filter_of)
            .and_then(|current| filters.iter().position(|f| *f == current));
        let files = options
            .get("files")
            .and_then(|v| Vec::<Vec<u8>>::try_from(v.try_clone().ok()?).ok())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|mut bytes| {
                while bytes.last() == Some(&0) {
                    bytes.pop();
                }
                let name = String::from_utf8(bytes).ok()?;
                Path::new(&name)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .collect();
        let choices = options
            .get("choices")
            .and_then(|v| {
                Vec::<(String, String, Vec<(String, String)>, String)>::try_from(
                    v.try_clone().ok()?,
                )
                .ok()
            })
            .unwrap_or_default()
            .into_iter()
            .map(|(id, label, options, default)| {
                let value = if options.is_empty() {
                    (default == "true").to_string()
                } else if options.iter().any(|(id, _)| id == &default) {
                    default
                } else {
                    options[0].0.clone()
                };
                FileChoice {
                    id,
                    label,
                    options,
                    value,
                }
            })
            .collect();
        Self {
            id,
            kind,
            app_id: app_id.chars().take(255).collect(),
            parent: String::new(),
            modal: options
                .get("modal")
                .and_then(|value| bool::try_from(value).ok())
                .unwrap_or(true),
            title: title.chars().take(200).collect(),
            accept_label: text(options, "accept_label").map(|l| l.replace('_', "")),
            multiple: kind == Kind::Open && flag(options, "multiple"),
            directory: kind == Kind::Open && flag(options, "directory"),
            filters,
            current_filter,
            current_name: text(options, "current_name").map(|n| n.replace('/', "")),
            current_folder: options.get("current_folder").and_then(bytes_path),
            current_file: options.get("current_file").and_then(bytes_path),
            files,
            choices,
        }
    }
}

/// `file://` URIs as the portal returns them, with reserved bytes escaped.
pub fn uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~!$&'()*+,;=:@".contains(&byte) {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

struct Chooser {
    events: mpsc::UnboundedSender<Event>,
    next: Mutex<u64>,
}

struct PortalRequest {
    id: u64,
    owner: zbus::names::OwnedUniqueName,
    events: mpsc::UnboundedSender<Event>,
    cancel: Option<std::sync::Arc<tokio::sync::Notify>>,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Request")]
impl PortalRequest {
    #[allow(
        clippy::unused_async,
        reason = "This method implements an asynchronous D-Bus interface."
    )]
    async fn close(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<()> {
        if header.sender() != Some(&*self.owner) {
            return Err(zbus::fdo::Error::AccessDenied(
                "Request belongs to another connection".into(),
            ));
        }
        let _ = self.events.send(Event::Close(self.id));
        if let Some(cancel) = &self.cancel {
            cancel.notify_one();
        }
        Ok(())
    }
}

impl Chooser {
    fn next_id(&self) -> u64 {
        let mut next = self
            .next
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *next += 1;
        *next
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Keep each caller field of the portal request explicit."
    )]
    async fn ask(
        &self,
        server: &zbus::ObjectServer,
        owner: Option<&zbus::names::UniqueName<'_>>,
        handle: ObjectPath<'_>,
        kind: Kind,
        app_id: &str,
        parent: &str,
        title: &str,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let Some(owner) = owner else {
            return (2, HashMap::new());
        };
        let id = self.next_id();
        let mut request = Request::parse(id, kind, app_id, title, &options);
        request.parent = parent.chars().take(512).collect();
        let handle: OwnedObjectPath = handle.into();
        if !matches!(
            server
                .at(
                    &handle,
                    PortalRequest {
                        id,
                        owner: owner.to_owned().into(),
                        events: self.events.clone(),
                        cancel: None,
                    },
                )
                .await,
            Ok(true)
        ) {
            return (2, HashMap::new());
        }
        let (reply, answer) = oneshot::channel();
        let outcome = if self
            .events
            .send(Event::Begin(request.clone(), reply))
            .is_ok()
        {
            answer.await.unwrap_or(Outcome::Cancelled)
        } else {
            Outcome::Cancelled
        };
        let _ = server.remove::<PortalRequest, _>(&handle).await;
        match outcome {
            Outcome::Cancelled => (1, HashMap::new()),
            Outcome::Chosen {
                paths,
                filter,
                choices,
                ..
            } => {
                if request.kind == Kind::Open
                    // A browser may be asking for a private window.
                    && !crate::search::catalogue::is_browser(&request.app_id)
                {
                    let files = paths.clone();
                    std::mem::drop(tokio::task::spawn_blocking(move || {
                        for path in files.iter().filter(|path| path.is_file()) {
                            crate::chooser_places::remember(path);
                        }
                    }));
                }
                let mut results = HashMap::new();
                let uris: Vec<String> = paths.iter().map(|p| uri(p)).collect();
                results.insert("uris".to_owned(), owned(Value::from(uris)));
                if let Some(filter) = filter.and_then(|i| request.filters.get(i)) {
                    let patterns: Vec<(u32, String)> = filter
                        .patterns
                        .iter()
                        .map(|p| match p {
                            Pattern::Glob(g) => (0, g.clone()),
                            Pattern::Mime(m) => (1, m.clone()),
                        })
                        .collect();
                    results.insert(
                        "current_filter".to_owned(),
                        owned(Value::from((filter.name.clone(), patterns))),
                    );
                }
                if !choices.is_empty() {
                    results.insert("choices".to_owned(), owned(Value::from(choices)));
                }
                if kind != Kind::Open {
                    results.insert("writable".to_owned(), owned(Value::from(true)));
                }
                (0, results)
            }
        }
    }
}

fn owned(value: Value<'_>) -> OwnedValue {
    value
        .try_to_owned()
        .unwrap_or_else(|_| OwnedValue::from(false))
}

struct Files(std::sync::Arc<Chooser>);

#[zbus::interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl Files {
    #[expect(
        clippy::too_many_arguments,
        reason = "The FileChooser D-Bus method supplies these arguments."
    )]
    async fn open_file(
        &self,
        #[zbus(object_server)] server: &zbus::ObjectServer,
        #[zbus(header)] header: zbus::message::Header<'_>,
        handle: ObjectPath<'_>,
        app_id: &str,
        parent_window: &str,
        title: &str,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        self.0
            .ask(
                server,
                header.sender(),
                handle,
                Kind::Open,
                app_id,
                parent_window,
                title,
                options,
            )
            .await
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "The FileChooser D-Bus method supplies these arguments."
    )]
    async fn save_file(
        &self,
        #[zbus(object_server)] server: &zbus::ObjectServer,
        #[zbus(header)] header: zbus::message::Header<'_>,
        handle: ObjectPath<'_>,
        app_id: &str,
        parent_window: &str,
        title: &str,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        self.0
            .ask(
                server,
                header.sender(),
                handle,
                Kind::Save,
                app_id,
                parent_window,
                title,
                options,
            )
            .await
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "The FileChooser D-Bus method supplies these arguments."
    )]
    async fn save_files(
        &self,
        #[zbus(object_server)] server: &zbus::ObjectServer,
        #[zbus(header)] header: zbus::message::Header<'_>,
        handle: ObjectPath<'_>,
        app_id: &str,
        parent_window: &str,
        title: &str,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        self.0
            .ask(
                server,
                header.sender(),
                handle,
                Kind::SaveFiles,
                app_id,
                parent_window,
                title,
                options,
            )
            .await
    }
    #[zbus(property)]
    fn version(&self) -> u32 {
        4
    }
}

struct Access {
    chooser: std::sync::Arc<Chooser>,
    peers: access_peer::Peers,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Access")]
impl Access {
    #[zbus(out_args("response", "results"))]
    #[allow(
        clippy::too_many_arguments,
        reason = "The view composes independent state and actions supplied by its caller."
    )]
    async fn access_dialog(
        &self,
        #[zbus(object_server)] server: &zbus::ObjectServer,
        #[zbus(connection)] connection: &zbus::Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
        handle: ObjectPath<'_>,
        app_id: &str,
        parent_window: &str,
        title: &str,
        subtitle: &str,
        body: &str,
        options: HashMap<String, OwnedValue>,
    ) -> zbus::fdo::Result<(u32, HashMap<String, OwnedValue>)> {
        let owner = self.peers.authorize(connection, header.sender()).await?;
        if !handle
            .as_str()
            .starts_with("/org/freedesktop/portal/desktop/request/")
        {
            return Err(zbus::fdo::Error::InvalidArgs(
                "Invalid Access request path".into(),
            ));
        }
        let chooser = &self.chooser;
        let id = chooser.next_id();
        let bounded = |text: &str, limit: usize| text.chars().take(limit).collect::<String>();
        let title = named_title(title, app_id).await;
        let request = AccessRequest {
            id,
            app_id: bounded(app_id, 255),
            parent: bounded(parent_window, 512),
            modal: options
                .get("modal")
                .and_then(|v| bool::try_from(v).ok())
                .unwrap_or(true),
            title: AccessText::Caller(bounded(&title, 200)),
            subtitle: AccessText::Caller(bounded(subtitle, 400)),
            body: AccessText::Caller(bounded(body, 1000)),
            grant_label: text(&options, "grant_label").map_or_else(
                || AccessText::Label("shell-allow".into()),
                |l| AccessText::Caller(bounded(&l.replace('_', ""), 40)),
            ),
            deny_label: text(&options, "deny_label").map_or_else(
                || AccessText::Label("shell-deny".into()),
                |l| AccessText::Caller(bounded(&l.replace('_', ""), 40)),
            ),
            choices: access_choices(&options),
        };
        let handle: OwnedObjectPath = handle.into();
        let cancel = std::sync::Arc::new(tokio::sync::Notify::new());
        if !server
            .at(
                &handle,
                PortalRequest {
                    id,
                    owner,
                    events: chooser.events.clone(),
                    cancel: Some(std::sync::Arc::clone(&cancel)),
                },
            )
            .await
            .map_err(zbus::fdo::Error::from)?
        {
            return Err(zbus::fdo::Error::FileExists(
                "Access request already open".into(),
            ));
        }
        let (reply, answer) = oneshot::channel();
        let answer = if chooser.events.send(Event::Access(request, reply)).is_ok() {
            tokio::select! {
                biased;
                () = cancel.notified() => AccessAnswer::default(),
                answer = answer => answer.unwrap_or_default(),
            }
        } else {
            AccessAnswer::default()
        };
        let _ = server.remove::<PortalRequest, _>(&handle).await;
        // Anything but an explicit grant is a refusal.
        if !answer.granted {
            return Ok((1, HashMap::new()));
        }
        let mut results = HashMap::new();
        if !answer.choices.is_empty() {
            let choices: Vec<(String, String)> = answer
                .choices
                .into_iter()
                .map(|(id, checked)| (id, checked.to_string()))
                .collect();
            results.insert("choices".to_owned(), owned(Value::from(choices)));
        }
        Ok((0, results))
    }
}

/// The title with the app's name in place of its ID.
async fn named_title(title: &str, app_id: &str) -> String {
    if !valid_app_id(app_id) || !title.contains(app_id) {
        return title.to_owned();
    }
    let id = app_id.to_owned();
    tokio::task::spawn_blocking(move || crate::search::catalogue::name_for_app_id(&id))
        .await
        .ok()
        .flatten()
        .map_or_else(|| title.to_owned(), |name| title.replace(app_id, &name))
}

/// Whether `id` is a Flatpak application ID: two or more dot-separated
/// elements of ASCII letters, digits, `_` and `-`, not starting with a digit.
#[must_use]
pub fn valid_app_id(id: &str) -> bool {
    let elements: Vec<&str> = id.split('.').collect();
    id.len() <= 255
        && elements.len() >= 2
        && elements.iter().all(|e| {
            !e.is_empty()
                && !e.starts_with(|c: char| c.is_ascii_digit())
                && e.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        })
}

// One `Exec` argument: quoted where the Desktop Entry spec reserves a
// character, then escaped once more for the string value it sits in.
fn exec_argument(arg: &str) -> Option<String> {
    if arg.is_empty() || arg.len() > 4096 || arg.chars().any(char::is_control) {
        return None;
    }
    if arg
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_-./=:,+@".contains(c))
    {
        return Some(arg.to_owned());
    }
    let mut quoted = String::from("\"");
    for c in arg.chars() {
        match c {
            '"' | '`' | '$' => {
                quoted.push_str("\\\\");
                quoted.push(c);
            }
            '\\' => quoted.push_str("\\\\\\\\"),
            '%' => quoted.push_str("%%"),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    Some(quoted)
}

/// The autostart entry that starts Flatpak app `id` with `commandline`, or
/// `None` for an invalid ID or argument.
#[must_use]
pub fn autostart_entry(id: &str, commandline: &[String]) -> Option<String> {
    if !valid_app_id(id) || commandline.is_empty() || commandline.len() > 64 {
        return None;
    }
    let command = exec_argument(&commandline[0])?;
    let args: Vec<String> = commandline[1..]
        .iter()
        .map(|arg| exec_argument(arg))
        .collect::<Option<_>>()?;
    let exec = std::iter::once(format!("flatpak run --command={command} {id}"))
        .chain(args)
        .collect::<Vec<_>>()
        .join(" ");
    // Scope this autostart entry to enzUI.
    Some(format!(
        "[Desktop Entry]\nType=Application\nName={id}\nExec={exec}\nX-Flatpak={id}\nOnlyShowIn=enzUI;\n"
    ))
}

fn autostart_path(id: &str) -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;
    Some(config.join("autostart").join(format!("{id}.desktop")))
}

fn set_autostart(id: &str, enable: bool, commandline: &[String]) -> bool {
    let Some(path) = autostart_path(id).filter(|_| valid_app_id(id)) else {
        return false;
    };
    if !enable {
        return match std::fs::remove_file(&path) {
            Ok(()) => true,
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        };
    }
    let Some(entry) = autostart_entry(id, commandline) else {
        return false;
    };
    let Some(directory) = path.parent() else {
        return false;
    };
    if std::fs::create_dir_all(directory).is_err() {
        return false;
    }
    let staged = directory.join(format!(".{id}.desktop.new"));
    std::fs::write(&staged, entry).is_ok() && std::fs::rename(&staged, &path).is_ok()
}

type WindowFeedRow = (String, String, u32, u64, u32, u32);

async fn mapped_apps(connection: &zbus::Connection) -> Option<Vec<String>> {
    let (_, known, apps) = connection
        .call_method(
            Some(crate::window_feed::SERVICE),
            crate::window_feed::PATH,
            Some("dev.enzim.Shell.Windows1"),
            "GetApps",
            &(),
        )
        .await
        .ok()?
        .body()
        .deserialize::<(u64, bool, Vec<WindowFeedRow>)>()
        .ok()?;
    if !known {
        return None;
    }
    let on_phones = crate::phone_link::open_apps().await;
    Some(
        apps.into_iter()
            .filter_map(|(app, _, _, _, mapped, _)| (mapped > 0).then_some(app))
            .chain(on_phones)
            .filter(|app| valid_app_id(app))
            .collect(),
    )
}

// A failed query or an incomplete first snapshot cannot justify telling
// someone that the app has no windows. Only a known absence can.
async fn known_windowless(connection: &zbus::Connection, app_id: &str) -> bool {
    valid_app_id(app_id)
        && mapped_apps(connection)
            .await
            .is_some_and(|apps| !apps.iter().any(|app| app == app_id))
}

struct Background {
    chooser: std::sync::Arc<Chooser>,
    /// Counts changes of the windows and icons that apps show.
    changes: tokio::sync::watch::Receiver<u64>,
}

async fn next(changes: &mut tokio::sync::watch::Receiver<u64>) {
    if changes.changed().await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Waits while the app shows an icon in the list of background apps, where the
/// person sees it and can quit it. Tells whether there was one.
async fn icon_gone(
    connection: &zbus::Connection,
    app_id: &str,
    changes: &mut tokio::sync::watch::Receiver<u64>,
) -> bool {
    // An app may take its icon away to put up another.
    const REPLACED: std::time::Duration = std::time::Duration::from_secs(5);
    let mut shown = false;
    while valid_app_id(app_id) && crate::tray::shows_icon_of(connection, app_id).await {
        shown = true;
        next(changes).await;
        if !known_windowless(connection, app_id).await {
            break;
        }
        if !crate::tray::shows_icon_of(connection, app_id).await {
            tokio::time::sleep(REPLACED).await;
        }
    }
    shown
}

/// The control group that holds the user's apps.
fn apps_cgroup() -> Option<PathBuf> {
    let own = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    let path = own.lines().find_map(|line| line.strip_prefix("0::/"))?;
    let (manager, _) = path.split_once(".service/")?;
    Some(PathBuf::from(format!(
        "/sys/fs/cgroup/{manager}.service/app.slice"
    )))
    .filter(|apps| apps.is_dir())
}

/// Whether the agent broker started the app, without its window, for a tool call.
fn runs_for_agent(apps: &Path, app_id: &str) -> bool {
    apps.join("app-enzimos\\x2dagent\\x2dflatpak.slice")
        .join(format!("enzimos-agent-flatpak@{app_id}.service"))
        .is_dir()
}

/// Waits while the app runs only for an agent, and tells whether it quit with
/// the agent's work. Once the person has opened its window and closed it again,
/// it is an ordinary background app.
async fn agent_done(
    connection: &zbus::Connection,
    app_id: &str,
    changes: &mut tokio::sync::watch::Receiver<u64>,
) -> bool {
    // Nothing announces the end of the agent's unit.
    const RECHECK: std::time::Duration = std::time::Duration::from_secs(30);
    let Some(apps) = apps_cgroup().filter(|_| valid_app_id(app_id)) else {
        return false;
    };
    if !runs_for_agent(&apps, app_id) {
        return false;
    }
    let mut opened = false;
    while runs_for_agent(&apps, app_id) {
        if let Some(mapped) = mapped_apps(connection).await {
            let open = mapped.iter().any(|app| app == app_id);
            if opened && !open {
                return false;
            }
            opened |= open;
        }
        let _ = tokio::time::timeout(RECHECK, next(changes)).await;
    }
    has_quit(app_id)
}

/// Whether no sandbox of the app is left.
fn has_quit(app_id: &str) -> bool {
    let Some(apps) = apps_cgroup() else {
        return false;
    };
    let sandbox = format!("app-flatpak-{}-", app_id.replace('-', "\\x2d"));
    ![apps.join(crate::window_feed::app_slice(app_id)), apps]
        .iter()
        .filter_map(|slice| std::fs::read_dir(slice).ok())
        .flat_map(Iterator::flatten)
        .any(|unit| unit.file_name().to_string_lossy().starts_with(&sandbox))
}

/// Whether an app without a window ends or opens one within a moment, so that
/// there is nothing to ask about it.
async fn settles(connection: &zbus::Connection, app_id: &str) -> bool {
    let running = !has_quit(app_id);
    for _ in 0..8 {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        if (running && has_quit(app_id)) || !known_windowless(connection, app_id).await {
            return true;
        }
    }
    false
}

fn background_result<E>(choice: Result<AccessAnswer, E>) -> u32 {
    match choice {
        Ok(answer) if answer.granted => 1,
        Ok(_) => 0,
        Err(_) => 2,
    }
}

/// The boolean choices of an AccessDialog call; choices with listed options are not offered.
fn access_choices(options: &HashMap<String, OwnedValue>) -> Vec<AccessChoice> {
    type Choice = (String, String, Vec<(String, String)>, String);
    let Some(value) = options.get("choices").and_then(|v| v.try_clone().ok()) else {
        return Vec::new();
    };
    let Ok(choices) = Vec::<Choice>::try_from(value) else {
        return Vec::new();
    };
    choices
        .into_iter()
        .filter(|(id, label, listed, _)| listed.is_empty() && !id.is_empty() && !label.is_empty())
        .take(4)
        .map(|(id, label, _, initial)| AccessChoice {
            id: id.chars().take(64).collect(),
            label: label.chars().filter(|c| !c.is_control()).take(80).collect(),
            checked: initial == "true",
        })
        .collect()
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Background")]
impl Background {
    async fn get_app_state(
        &self,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> zbus::fdo::Result<HashMap<String, OwnedValue>> {
        let apps = mapped_apps(connection)
            .await
            .ok_or_else(|| zbus::fdo::Error::Failed("Window list unavailable".into()))?;
        Ok(apps
            .into_iter()
            .map(|app| (app, OwnedValue::from(1u32)))
            .collect())
    }

    // Background response codes: 1 allows, 0 closes the app, and 2 allows only this request.
    async fn notify_background(
        &self,
        #[zbus(connection)] connection: &zbus::Connection,
        #[zbus(object_server)] server: &zbus::ObjectServer,
        #[zbus(header)] header: zbus::message::Header<'_>,
        handle: ObjectPath<'_>,
        app_id: &str,
        name: &str,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let Some(owner) = header.sender() else {
            return (2, HashMap::new());
        };
        // Snapshot the change counter before querying so an intervening window map is not missed.
        let mut changes = self.changes.clone();
        changes.borrow_and_update();
        if !known_windowless(connection, app_id).await {
            return (
                0,
                HashMap::from([("result".to_owned(), OwnedValue::from(2u32))]),
            );
        }

        let chooser = &self.chooser;
        let id = chooser.next_id();
        let name: String = name.chars().filter(|c| !c.is_control()).take(80).collect();
        let shown = if name.trim().is_empty() {
            app_id.chars().take(80).collect()
        } else {
            name
        };
        let request = AccessRequest {
            id,
            app_id: app_id.chars().take(255).collect(),
            parent: String::new(),
            modal: false,
            title: AccessText::Background(shown),
            subtitle: AccessText::Label("shell-it-has-no-open-windows".into()),
            body: AccessText::Label(
                "shell-allow-it-to-keep-running-if-you-close-it-any-work-it-is-doing-stops".into(),
            ),
            grant_label: AccessText::Label("shell-allow".into()),
            deny_label: AccessText::Label("shell-close-it".into()),
            choices: Vec::new(),
        };
        let handle: OwnedObjectPath = handle.into();
        let cancel = std::sync::Arc::new(tokio::sync::Notify::new());
        if !matches!(
            server
                .at(
                    &handle,
                    PortalRequest {
                        id,
                        owner: owner.to_owned().into(),
                        events: chooser.events.clone(),
                        cancel: Some(std::sync::Arc::clone(&cancel)),
                    },
                )
                .await,
            Ok(true)
        ) {
            return (2, HashMap::new());
        }
        let settled = tokio::select! {
            () = cancel.notified() => true,
            settled = async {
                agent_done(connection, app_id, &mut changes).await
                    || settles(connection, app_id).await
            } => settled,
        };
        let result = loop {
            if settled {
                break 2;
            }
            let had_icon = tokio::select! {
                biased;
                () = cancel.notified() => break 2,
                shown = icon_gone(connection, app_id, &mut changes) => shown,
            };
            if (had_icon && has_quit(app_id)) || !known_windowless(connection, app_id).await {
                break 2;
            }
            let (reply, mut answer) = oneshot::channel();
            let asked = Event::Access(request.clone(), reply);
            if chooser.events.send(asked).is_err() {
                break 2;
            }
            let answered = loop {
                tokio::select! {
                    biased;
                    choice = &mut answer => break Some(background_result(choice)),
                    () = cancel.notified() => break Some(background_result(answer.try_recv())),
                    () = next(&mut changes) => {
                        let dismiss = !known_windowless(connection, app_id).await;
                        if dismiss || crate::tray::shows_icon_of(connection, app_id).await {
                            break match answer.try_recv() {
                                Ok(answer) => Some(u32::from(answer.granted)),
                                Err(_) => {
                                    let _ = chooser.events.send(Event::Close(id));
                                    dismiss.then_some(2)
                                }
                            };
                        }
                    }
                }
            };
            if let Some(result) = answered {
                break result;
            }
        };
        let _ = server.remove::<PortalRequest, _>(&handle).await;
        (
            0,
            HashMap::from([("result".to_owned(), OwnedValue::from(result))]),
        )
    }

    async fn enable_autostart(
        &self,
        app_id: &str,
        enable: bool,
        commandline: Vec<String>,
        _flags: u32,
    ) -> bool {
        let app_id = app_id.to_owned();
        tokio::task::spawn_blocking(move || set_autostart(&app_id, enable, &commandline))
            .await
            .unwrap_or(false)
    }

    #[zbus(signal)]
    async fn running_applications_changed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
    ) -> zbus::Result<()>;
}

#[path = "portal_print.rs"]
pub mod print_portal;

mod dialogs;
pub use dialogs::{
    ApplicationChoice, PortalDialog, PortalDialogAnswer, PortalDialogKind, UsbDevice,
    WallpaperTarget,
};
#[path = "portal_inhibit.rs"]
pub(crate) mod portal_inhibit;
#[path = "portal_lockdown.rs"]
mod portal_lockdown;
#[path = "portal_notification.rs"]
pub(crate) mod portal_notification;

const FRONTEND: &str = "org.freedesktop.portal.Desktop";

async fn require_frontend(
    connection: &zbus::Connection,
    header: &zbus::message::Header<'_>,
) -> zbus::fdo::Result<String> {
    require_owner(connection, header, FRONTEND).await
}

async fn require_owner(
    connection: &zbus::Connection,
    header: &zbus::message::Header<'_>,
    name: &str,
) -> zbus::fdo::Result<String> {
    let bus = zbus::fdo::DBusProxy::new(connection).await?;
    let owner = bus
        .get_name_owner(name.try_into().map_err(zbus::Error::from)?)
        .await?;
    if header.sender() != Some(&owner) {
        return Err(zbus::fdo::Error::AccessDenied(format!(
            "Only {name} may call this interface"
        )));
    }
    Ok(owner.to_string())
}

#[path = "desktop_portal_settings.rs"]
mod settings_portal;
use settings_portal::{Appearance, Preferences};
pub use settings_portal::{color_scheme, selects};

async fn serve_on(
    builder: zbus::connection::Builder<'_>,
    events: mpsc::UnboundedSender<Event>,
) -> Result<zbus::Connection, String> {
    serve_on_with_peers(builder, events, access_peer::Peers::installed()).await
}

async fn serve_on_with_peers(
    builder: zbus::connection::Builder<'_>,
    events: mpsc::UnboundedSender<Event>,
    peers: access_peer::Peers,
) -> Result<zbus::Connection, String> {
    let chooser = std::sync::Arc::new(Chooser {
        events,
        next: Mutex::new(0),
    });
    let (changes_tx, changes_rx) = tokio::sync::watch::channel(0u64);
    let inhibit = portal_inhibit::Inhibit::default();
    let connection = dialogs::register(builder, std::sync::Arc::clone(&chooser))?
        .serve_at(PATH, Files(std::sync::Arc::clone(&chooser)))
        .map_err(|_| tr("shell-could-not-publish-the-file-chooser"))?
        .serve_at(
            PATH,
            Access {
                chooser: std::sync::Arc::clone(&chooser),
                peers,
            },
        )
        .map_err(|_| tr("shell-could-not-publish-the-access-dialog"))?
        .serve_at(
            PATH,
            print_portal::Print::new(std::sync::Arc::clone(&chooser)),
        )
        .map_err(|error| format!("Could not publish Print portal: {error}"))?
        .serve_at(
            PATH,
            Background {
                chooser,
                changes: changes_rx,
            },
        )
        .map_err(|_| tr("shell-could-not-publish-the-background-portal"))?
        .serve_at(
            PATH,
            Appearance {
                preferences: Mutex::new(Preferences::load()),
            },
        )
        .map_err(|_| tr("shell-could-not-publish-the-appearance-settings"))?
        .serve_at(PATH, inhibit.clone())
        .and_then(|builder| builder.serve_at(PATH, portal_notification::Notification))
        .and_then(|builder| builder.serve_at(PATH, portal_lockdown::Lockdown::new()))
        .map_err(|error| error.to_string())?
        .name(BUS_NAME)
        .map_err(|_| tr("shell-invalid-portal-name"))?
        .build()
        .await
        .map_err(|_| tr("shell-another-file-chooser-backend-already-runs"))?;
    let inhibit_connection = connection.clone();
    tokio::spawn(async move {
        if let Err(error) = inhibit.watch(&inhibit_connection).await {
            eprintln!("enzimos-portal: inhibitor monitor: {error}");
        }
    });
    // Install the window-feed subscription before returning so no change signal is lost.
    if let Ok(background) = connection
        .object_server()
        .interface::<_, Background>(PATH)
        .await
        && let Ok(rule) = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("dev.enzim.Shell.Windows1")
            .and_then(|rule| rule.member("Changed"))
        && let Ok(mut changes) =
            zbus::MessageStream::for_match_rule(rule.build(), &connection, Some(16)).await
    {
        let changes_tx = changes_tx.clone();
        tokio::spawn(async move {
            use iced::futures::StreamExt;
            while changes.next().await.is_some() {
                changes_tx.send_modify(|revision| *revision = revision.wrapping_add(1));
                let _ = Background::running_applications_changed(background.signal_emitter()).await;
            }
        });
    }
    for (interface, member) in [
        ("org.kde.StatusNotifierWatcher", None),
        ("org.kde.StatusNotifierItem", Some("NewStatus")),
    ] {
        if let Ok(mut rule) = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(interface)
        {
            if let Some(member) = member {
                rule = rule.member(member).map_err(|error| error.to_string())?;
            }
            if let Ok(mut icons) =
                zbus::MessageStream::for_match_rule(rule.build(), &connection, Some(16)).await
            {
                let changes_tx = changes_tx.clone();
                tokio::spawn(async move {
                    use iced::futures::StreamExt;
                    while icons.next().await.is_some() {
                        changes_tx.send_modify(|revision| *revision = revision.wrapping_add(1));
                    }
                });
            }
        }
    }
    Ok(connection)
}

/// Serves the backend on the session bus until the connection drops.
pub async fn run(events: mpsc::UnboundedSender<Event>) -> Result<(), String> {
    let builder = zbus::connection::Builder::session().map_err(|_| tr("shell-no-session-bus"))?;
    let connection = serve_on(builder, events.clone()).await?;
    // Give sandboxed scan clients a dedicated bus connection, separate from the
    // desktop backend. Scanner registration must not disable the other portals.
    let _scanner = match scan::serve(events.clone()).await {
        Ok(bus) => Some(bus),
        Err(error) => {
            eprintln!("enzimos-portal: scanner unavailable: {error}");
            None
        }
    };
    let update = async {
        const SERVICE: &str = "enzimos-portal";
        crate::dialog_process::replacement(SERVICE).await;
        loop {
            if tokio::time::timeout(
                std::time::Duration::from_secs(5),
                connection.monitor_activity(),
            )
            .await
            .is_ok()
            {
                continue;
            }
            // A frontend keeps settings and background signal subscriptions
            // across requests. Its disappearance is the handover boundary.
            let Ok(bus) = zbus::fdo::DBusProxy::new(&connection).await else {
                continue;
            };
            let Ok(name) = zbus::names::BusName::try_from("org.freedesktop.portal.Desktop") else {
                continue;
            };
            if !matches!(bus.name_has_owner(name).await, Ok(false)) {
                continue;
            }
            let server = connection.object_server();
            let Ok(inhibit) = server.interface::<_, portal_inhibit::Inhibit>(PATH).await else {
                continue;
            };
            let Ok(print) = server.interface::<_, print_portal::Print>(PATH).await else {
                continue;
            };
            if inhibit.get().await.active() || print.get().await.busy() || renderer::busy() {
                continue;
            }
            if crate::dialog_process::stale(SERVICE) {
                return crate::dialog_process::restart(SERVICE);
            }
        }
    };
    tokio::select! {
        result=settings_portal::follow(&connection,events)=>result,
        result=update=>result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_portal_behaviour() {
        {
            let filter = |name: &str, glob: &str| (name.to_owned(), vec![(0u32, glob.to_owned())]);
            let mut options: HashMap<String, OwnedValue> = HashMap::new();
            options.insert(
                "filters".into(),
                owned(Value::from(vec![
                    filter("Text", "*.txt"),
                    filter("All", "*"),
                ])),
            );
            options.insert(
                "current_filter".into(),
                owned(Value::from(filter("All", "*"))),
            );
            options.insert("multiple".into(), owned(Value::from(true)));
            options.insert("accept_label".into(), owned(Value::from("_Import")));
            options.insert(
                "current_name".into(),
                owned(Value::from("../evil/name.txt")),
            );
            options.insert(
                "current_folder".into(),
                owned(Value::from(b"/home/ann/Documents\0".to_vec())),
            );
            let open = Request::parse(
                1,
                Kind::Open,
                "org.example.App",
                "Open a document",
                &options,
            );
            assert_eq!(open.filters.len(), 2);
            assert_eq!(open.current_filter, Some(1));
            assert!(open.multiple);
            assert_eq!(open.accept_label.as_deref(), Some("Import"));
            assert_eq!(
                open.current_folder,
                Some(PathBuf::from("/home/ann/Documents"))
            );
            let save = Request::parse(2, Kind::Save, "org.example.App", "Save", &options);
            assert!(!save.multiple, "only an open request selects several files");
            assert_eq!(save.current_name.as_deref(), Some("..evilname.txt"));
            options.insert(
                "current_folder".into(),
                owned(Value::from(b"relative\0".to_vec())),
            );
            assert_eq!(
                Request::parse(3, Kind::Open, "", "", &options).current_folder,
                None
            );
        }
        {
            assert!(
                valid_app_id("org.example.App")
                    && !valid_app_id("App")
                    && !valid_app_id("org.1bad.App")
                    && !valid_app_id("org.ex ample.App")
            );
            let entry = autostart_entry(
                "org.example.App",
                &[
                    "app".into(),
                    "--background".into(),
                    "a b$c".into(),
                    "50%".into(),
                ],
            )
            .unwrap();
            assert!(entry.contains("Exec=flatpak run --command=app org.example.App --background \"a b\\\\$c\" \"50%%\"\n"), "{entry}");
            assert!(entry.contains("X-Flatpak=org.example.App\n"));
            assert!(entry.contains("OnlyShowIn=enzUI;\n"));
            assert!(autostart_entry("org.example.App", &["app\nX-Evil=1".into()]).is_none());
            assert!(autostart_entry("bad", &["app".into()]).is_none());
            assert!(autostart_entry("org.example.App", &[]).is_none());
        }
    }

    struct PrivateBus {
        address: String,
        child: std::process::Child,
    }

    impl PrivateBus {
        fn start() -> Self {
            use std::io::{BufRead, BufReader};
            use std::process::{Command, Stdio};
            let mut child = Command::new("dbus-daemon")
                .args([
                    "--session",
                    "--nopidfile",
                    "--nosyslog",
                    "--print-address=1",
                ])
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("dbus-daemon should start for portal tests");
            let mut address = String::new();
            BufReader::new(child.stdout.take().expect("dbus-daemon stdout"))
                .read_line(&mut address)
                .expect("dbus-daemon should print its address");
            Self {
                address: address.trim().to_owned(),
                child,
            }
        }
    }

    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn test_access_peers() -> access_peer::Peers {
        let executable = std::env::current_exe().expect("test executable");
        access_peer::Peers {
            frontend: executable.clone(),
            broker: executable.clone(),
            remote: executable,
        }
    }

    async fn connect_test_peer(bus: &PrivateBus, name: &'static str) -> zbus::Connection {
        zbus::connection::Builder::address(bus.address.as_str())
            .expect("client address")
            .name(name)
            .expect("peer name")
            .build()
            .await
            .expect("connect peer")
    }

    #[tokio::test]
    async fn access_requires_installed_bus_owner_and_close_requires_request_owner() {
        use std::time::Duration;

        let bus = PrivateBus::start();
        let builder = || zbus::connection::Builder::address(bus.address.as_str()).unwrap();
        let (events_tx, mut events_rx) = mpsc::unbounded_channel();
        let mut peers = test_access_peers();
        peers.broker = std::env::current_exe()
            .unwrap()
            .with_file_name("missing-broker");
        let _portal_conn = serve_on_with_peers(builder(), events_tx, peers)
            .await
            .unwrap();
        let frontend = connect_test_peer(&bus, access_peer::FRONTEND).await;
        let wrong_executable = builder()
            .name(access_peer::BROKER)
            .unwrap()
            .build()
            .await
            .unwrap();
        let unrelated = builder().build().await.unwrap();
        let handle = "/org/freedesktop/portal/desktop/request/access_owner";
        let ask = |connection: zbus::Connection| async move {
            connection
                .call_method(
                    Some(BUS_NAME),
                    PATH,
                    Some("org.freedesktop.impl.portal.Access"),
                    "AccessDialog",
                    &(
                        ObjectPath::try_from(handle).unwrap(),
                        "org.example.App",
                        "wayland:exported-handle",
                        "Allow access?",
                        "Subtitle",
                        "Body",
                        HashMap::from([("modal", OwnedValue::from(false))]),
                    ),
                )
                .await
        };
        let close = |connection: zbus::Connection| async move {
            connection
                .call_method(
                    Some(BUS_NAME),
                    handle,
                    Some("org.freedesktop.impl.portal.Request"),
                    "Close",
                    &(),
                )
                .await
        };
        let access_denied = |result: zbus::Result<zbus::Message>| {
            assert!(matches!(result, Err(zbus::Error::MethodError(name, ..))
                if name == "org.freedesktop.DBus.Error.AccessDenied"));
        };

        access_denied(ask(wrong_executable).await);
        access_denied(ask(unrelated.clone()).await);
        assert!(events_rx.try_recv().is_err());

        let pending = tokio::spawn(ask(frontend.clone()));
        let Event::Access(request, _reply) =
            tokio::time::timeout(Duration::from_secs(5), events_rx.recv())
                .await
                .unwrap()
                .unwrap()
        else {
            panic!("expected Access event");
        };
        assert_eq!(request.parent, "wayland:exported-handle");
        assert!(!request.modal);
        assert_eq!(request.app_id, "org.example.App");
        assert_eq!(request.title.text(), "Allow access?");
        assert_eq!(request.subtitle.text(), "Subtitle");
        assert_eq!(request.body.text(), "Body");

        access_denied(close(unrelated).await);
        let duplicate = ask(frontend.clone()).await;
        assert!(matches!(duplicate, Err(zbus::Error::MethodError(name, ..))
            if name == "org.freedesktop.DBus.Error.FileExists"));
        assert!(events_rx.try_recv().is_err());

        close(frontend).await.unwrap();
        let answer = tokio::time::timeout(Duration::from_secs(5), pending)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let (response, _): (u32, HashMap<String, OwnedValue>) =
            answer.body().deserialize().unwrap();
        assert_eq!(response, 1);
        assert!(matches!(events_rx.try_recv(), Ok(Event::Close(id)) if id == request.id));
    }

    #[tokio::test]
    async fn remote_desktop_backend_can_ask_for_control_and_withdraw_the_prompt() {
        use std::time::Duration;

        let bus = PrivateBus::start();
        let builder = || zbus::connection::Builder::address(bus.address.as_str()).unwrap();
        let (events_tx, mut events_rx) = mpsc::unbounded_channel();
        let _portal_conn = serve_on_with_peers(builder(), events_tx, test_access_peers())
            .await
            .unwrap();
        let remote = connect_test_peer(&bus, access_peer::REMOTE).await;
        let handle = "/org/freedesktop/portal/desktop/request/enzui_remote/r1";
        let pending = tokio::spawn({
            let remote = remote.clone();
            async move {
                remote
                    .call_method(
                        Some(BUS_NAME),
                        PATH,
                        Some("org.freedesktop.impl.portal.Access"),
                        "AccessDialog",
                        &(
                            ObjectPath::try_from(handle).unwrap(),
                            "",
                            "",
                            "Allow the Assistant to control this computer?",
                            "Subtitle",
                            "Body",
                            HashMap::<String, OwnedValue>::new(),
                        ),
                    )
                    .await
            }
        });
        let Event::Access(request, _reply) =
            tokio::time::timeout(Duration::from_secs(5), events_rx.recv())
                .await
                .unwrap()
                .unwrap()
        else {
            panic!("expected Access event");
        };
        assert_eq!(
            request.title.text(),
            "Allow the Assistant to control this computer?"
        );

        // A session that ends while its prompt is open withdraws the prompt.
        remote
            .call_method(
                Some(BUS_NAME),
                handle,
                Some("org.freedesktop.impl.portal.Request"),
                "Close",
                &(),
            )
            .await
            .unwrap();
        let answer = tokio::time::timeout(Duration::from_secs(5), pending)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let (response, _): (u32, HashMap<String, OwnedValue>) =
            answer.body().deserialize().unwrap();
        assert_eq!(response, 1);
        assert!(matches!(events_rx.try_recv(), Ok(Event::Close(id)) if id == request.id));
    }

    #[derive(Default)]
    struct MockFeedState {
        generation: u64,
        known: bool,
        apps: Vec<WindowFeedRow>,
    }

    struct MockWindowsFeed(std::sync::Arc<Mutex<MockFeedState>>);

    #[zbus::interface(name = "dev.enzim.Shell.Windows1")]
    impl MockWindowsFeed {
        fn get_apps(&self) -> (u64, bool, Vec<WindowFeedRow>) {
            let state = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (state.generation, state.known, state.apps.clone())
        }

        #[zbus(signal)]
        async fn changed(
            emitter: &zbus::object_server::SignalEmitter<'_>,
            generation: u64,
        ) -> zbus::Result<()>;
    }

    fn calendar_row(app_id: &str, mapped: u32) -> WindowFeedRow {
        (
            app_id.to_owned(),
            format!("app-flatpak-{app_id}-1.scope"),
            414_151,
            13_345_381,
            mapped,
            0,
        )
    }

    fn notify_result(reply: &(u32, HashMap<String, OwnedValue>)) -> u32 {
        assert_eq!(reply.0, 0);
        u32::try_from(reply.1.get("result").expect("result key")).expect("result u32")
    }

    #[tokio::test]
    async fn access_dialog_returns_offered_choices_only_when_granted() {
        use std::time::Duration;
        type Choice = (String, String, Vec<(String, String)>, String);

        let bus = PrivateBus::start();
        let (events_tx, mut events_rx) = mpsc::unbounded_channel();
        let portal_builder =
            zbus::connection::Builder::address(bus.address.as_str()).expect("portal address");
        let _portal_conn = serve_on_with_peers(portal_builder, events_tx, test_access_peers())
            .await
            .expect("serve portal");
        let client = connect_test_peer(&bus, access_peer::BROKER).await;
        let ask = |handle: &'static str| {
            let client = client.clone();
            tokio::spawn(async move {
                let choices: Vec<Choice> = vec![
                    (
                        "persist".into(),
                        "Allow after restart".into(),
                        vec![],
                        "false".into(),
                    ),
                    (
                        "mode".into(),
                        "Mode".into(),
                        vec![("a".into(), "A".into())],
                        "a".into(),
                    ),
                ];
                let options = HashMap::from([("choices".to_owned(), owned(Value::from(choices)))]);
                client
                    .call_method(
                        Some(BUS_NAME),
                        PATH,
                        Some("org.freedesktop.impl.portal.Access"),
                        "AccessDialog",
                        &(
                            ObjectPath::try_from(handle).expect("handle"),
                            "org.example.Remote",
                            "",
                            "Control?",
                            "",
                            "",
                            options,
                        ),
                    )
                    .await
                    .expect("AccessDialog call")
                    .body()
                    .deserialize::<(u32, HashMap<String, OwnedValue>)>()
                    .expect("AccessDialog reply")
            })
        };
        let answer = |granted| AccessAnswer {
            granted,
            choices: vec![("persist".into(), true)],
        };

        let pending = ask("/org/freedesktop/portal/desktop/request/choices1");
        match tokio::time::timeout(Duration::from_secs(5), events_rx.recv())
            .await
            .expect("event timeout")
            .expect("event")
        {
            Event::Access(request, reply) => {
                assert_eq!(
                    request.choices,
                    vec![AccessChoice {
                        id: "persist".into(),
                        label: "Allow after restart".into(),
                        checked: false,
                    }]
                );
                reply.send(answer(true)).expect("send");
            }
            other => panic!("unexpected event: {other:?}"),
        }
        let (response, results) = pending.await.expect("join");
        assert_eq!(response, 0);
        let returned = Vec::<(String, String)>::try_from(
            results
                .get("choices")
                .expect("choices")
                .try_clone()
                .expect("clone"),
        )
        .expect("a(ss)");
        assert_eq!(returned, vec![("persist".to_owned(), "true".to_owned())]);

        let pending = ask("/org/freedesktop/portal/desktop/request/choices2");
        match tokio::time::timeout(Duration::from_secs(5), events_rx.recv())
            .await
            .expect("event timeout")
            .expect("event")
        {
            Event::Access(_, reply) => reply.send(answer(false)).expect("send"),
            other => panic!("unexpected event: {other:?}"),
        }
        let (response, results) = pending.await.expect("join");
        assert_eq!(response, 1);
        assert!(results.is_empty());
    }

    #[tokio::test]
    async fn background_prompt_respects_live_windows_and_close_lifecycle() {
        use std::time::Duration;

        let bus = PrivateBus::start();
        let feed_state = std::sync::Arc::new(Mutex::new(MockFeedState {
            generation: 1,
            known: true,
            apps: vec![calendar_row("dev.enzim.Calendar", 1)],
        }));
        let feed_conn = zbus::connection::Builder::address(bus.address.as_str())
            .expect("feed address")
            .serve_at(
                crate::window_feed::PATH,
                MockWindowsFeed(std::sync::Arc::clone(&feed_state)),
            )
            .expect("serve mock feed")
            .name(crate::window_feed::SERVICE)
            .expect("feed bus name")
            .build()
            .await
            .expect("connect mock feed");
        let feed_iface = feed_conn
            .object_server()
            .interface::<_, MockWindowsFeed>(crate::window_feed::PATH)
            .await
            .expect("feed interface");

        let (events_tx, mut events_rx) = mpsc::unbounded_channel();
        let portal_builder =
            zbus::connection::Builder::address(bus.address.as_str()).expect("portal address");
        let _portal_conn = serve_on_with_peers(portal_builder, events_tx, test_access_peers())
            .await
            .expect("serve portal");

        let client = connect_test_peer(&bus, access_peer::FRONTEND).await;

        let call_notify = |client: zbus::Connection, handle: &'static str, app_id: &'static str| {
            tokio::spawn(async move {
                let path = ObjectPath::try_from(handle).expect("handle path");
                client
                    .call_method(
                        Some(BUS_NAME),
                        PATH,
                        Some("org.freedesktop.impl.portal.Background"),
                        "NotifyBackground",
                        &(path, app_id, "Calendar"),
                    )
                    .await
                    .expect("NotifyBackground call")
                    .body()
                    .deserialize::<(u32, HashMap<String, OwnedValue>)>()
                    .expect("NotifyBackground reply")
            })
        };

        let reply = tokio::time::timeout(
            Duration::from_secs(5),
            call_notify(
                client.clone(),
                "/org/freedesktop/portal/desktop/notify/background1",
                "dev.enzim.Calendar",
            ),
        )
        .await
        .expect("stale prompt timeout")
        .expect("stale prompt join");
        assert_eq!(notify_result(&reply), 2);
        assert!(events_rx.try_recv().is_err());

        {
            let mut state = feed_state.lock().unwrap();
            state.generation = 2;
            state.known = true;
            state.apps.clear();
        }
        let pending = call_notify(
            client.clone(),
            "/org/freedesktop/portal/desktop/notify/reopened",
            "dev.enzim.Calendar",
        );
        tokio::time::sleep(Duration::from_millis(400)).await;
        feed_state.lock().unwrap().apps = vec![calendar_row("dev.enzim.Calendar", 1)];
        let reply = tokio::time::timeout(Duration::from_secs(5), pending)
            .await
            .expect("reopened timeout")
            .expect("reopened join");
        assert_eq!(notify_result(&reply), 2);
        assert!(events_rx.try_recv().is_err());
        feed_state.lock().unwrap().apps.clear();

        let mut pending = call_notify(
            client.clone(),
            "/org/freedesktop/portal/desktop/notify/background2",
            "dev.enzim.Calendar",
        );
        let (request_id, _kept_reply) =
            match tokio::time::timeout(Duration::from_secs(5), events_rx.recv())
                .await
                .expect("access event timeout")
                .expect("access event")
            {
                Event::Access(req, reply) => {
                    assert_eq!(req.app_id, "dev.enzim.Calendar");
                    (req.id, reply)
                }
                other => panic!("unexpected event: {other:?}"),
            };

        {
            let mut state = feed_state.lock().unwrap();
            state.generation = 3;
            state.apps = vec![calendar_row("dev.enzim.Notes", 1)];
        }
        MockWindowsFeed::changed(feed_iface.signal_emitter(), 3)
            .await
            .expect("emit changed 3");
        assert!(
            tokio::time::timeout(Duration::from_millis(150), &mut pending)
                .await
                .is_err(),
            "unrelated app mapping must not dismiss Calendar prompt"
        );
        assert!(events_rx.try_recv().is_err());

        {
            let mut state = feed_state.lock().unwrap();
            state.generation = 4;
            state.apps = vec![
                calendar_row("dev.enzim.Notes", 1),
                calendar_row("dev.enzim.Calendar", 1),
            ];
        }
        MockWindowsFeed::changed(feed_iface.signal_emitter(), 4)
            .await
            .expect("emit changed 4");
        let reply = tokio::time::timeout(Duration::from_secs(5), pending)
            .await
            .expect("auto-dismiss timeout")
            .expect("auto-dismiss join");
        assert_eq!(notify_result(&reply), 2);
        match tokio::time::timeout(Duration::from_secs(5), events_rx.recv())
            .await
            .expect("close event timeout")
            .expect("close event")
        {
            Event::Close(closed_id) => assert_eq!(closed_id, request_id),
            other => panic!("expected Close({request_id}), got {other:?}"),
        }

        {
            let mut state = feed_state.lock().unwrap();
            state.generation = 5;
            state.known = false;
            state.apps = vec![calendar_row("dev.enzim.Calendar", 1)];
        }
        let pending = call_notify(
            client.clone(),
            "/org/freedesktop/portal/desktop/notify/background3",
            "dev.enzim.Calendar",
        );
        let reply = tokio::time::timeout(Duration::from_secs(5), pending)
            .await
            .expect("unknown inventory timeout")
            .expect("unknown inventory join");
        assert_eq!(notify_result(&reply), 2);
        assert!(events_rx.try_recv().is_err());

        {
            let mut state = feed_state.lock().unwrap();
            state.generation = 6;
            state.known = true;
            state.apps.clear();
        }
        let pending = call_notify(
            client.clone(),
            "/org/freedesktop/portal/desktop/notify/background_allow",
            "dev.enzim.Calendar",
        );
        match tokio::time::timeout(Duration::from_secs(5), events_rx.recv())
            .await
            .expect("allow event timeout")
            .expect("allow event")
        {
            Event::Access(_, reply) => reply.send(true.into()).expect("send allow"),
            other => panic!("unexpected event: {other:?}"),
        }
        let reply = tokio::time::timeout(Duration::from_secs(5), pending)
            .await
            .expect("allow timeout")
            .expect("allow join");
        assert_eq!(notify_result(&reply), 1);

        let pending = call_notify(
            client.clone(),
            "/org/freedesktop/portal/desktop/notify/background4",
            "dev.enzim.Calendar",
        );
        match tokio::time::timeout(Duration::from_secs(5), events_rx.recv())
            .await
            .expect("deny event timeout")
            .expect("deny event")
        {
            Event::Access(_, reply) => reply.send(false.into()).expect("send deny"),
            other => panic!("unexpected event: {other:?}"),
        }
        let reply = tokio::time::timeout(Duration::from_secs(5), pending)
            .await
            .expect("deny timeout")
            .expect("deny join");
        assert_eq!(notify_result(&reply), 0);

        let handle5 = "/org/freedesktop/portal/desktop/notify/background5";
        let pending = call_notify(client.clone(), handle5, "dev.enzim.Calendar");
        let (request_id, _kept_reply) =
            match tokio::time::timeout(Duration::from_secs(5), events_rx.recv())
                .await
                .expect("close-test event timeout")
                .expect("close-test event")
            {
                Event::Access(req, reply) => (req.id, reply),
                other => panic!("unexpected event: {other:?}"),
            };
        client
            .call_method(
                Some(BUS_NAME),
                handle5,
                Some("org.freedesktop.impl.portal.Request"),
                "Close",
                &(),
            )
            .await
            .expect("Request.Close call");
        let reply = tokio::time::timeout(Duration::from_secs(5), pending)
            .await
            .expect("request close timeout")
            .expect("request close join");
        assert_eq!(notify_result(&reply), 2);
        match tokio::time::timeout(Duration::from_secs(5), events_rx.recv())
            .await
            .expect("request close event timeout")
            .expect("request close event")
        {
            Event::Close(closed_id) => assert_eq!(closed_id, request_id),
            other => panic!("expected Close({request_id}), got {other:?}"),
        }

        let access_handle = "/org/freedesktop/portal/desktop/request/access1";
        let access_call = {
            let client = client.clone();
            tokio::spawn(async move {
                let path = ObjectPath::try_from(access_handle).expect("access handle");
                let options: HashMap<String, OwnedValue> = HashMap::new();
                client
                    .call_method(
                        Some(BUS_NAME),
                        PATH,
                        Some("org.freedesktop.impl.portal.Access"),
                        "AccessDialog",
                        &(
                            path,
                            "dev.enzim.Calendar",
                            "",
                            "Allow access?",
                            "",
                            "",
                            options,
                        ),
                    )
                    .await
                    .expect("AccessDialog call")
                    .body()
                    .deserialize::<(u32, HashMap<String, OwnedValue>)>()
                    .expect("AccessDialog reply")
            })
        };
        match tokio::time::timeout(Duration::from_secs(5), events_rx.recv())
            .await
            .expect("access dialog event timeout")
            .expect("access dialog event")
        {
            Event::Access(_, reply) => drop(reply),
            other => panic!("unexpected event: {other:?}"),
        }
        let (access_response, _) = tokio::time::timeout(Duration::from_secs(5), access_call)
            .await
            .expect("access dialog timeout")
            .expect("access dialog join");
        assert_eq!(access_response, 1);
    }
}
