//! XDG MIME defaults from installed desktop entries; terminal choice uses compositor
//! preferences.

use enzimos_shell::i18n::tr;
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub const RETIRED_ASSISTANT_DESKTOP_ID: &str = "dev.enzim.Assistant.desktop";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Web,
    Mail,
    Calendar,
    Music,
    Video,
    Photos,
    Files,
    Text,
    Pdf,
    Terminal,
}

impl Kind {
    pub const ALL: [Self; 10] = [
        Self::Web,
        Self::Mail,
        Self::Calendar,
        Self::Music,
        Self::Video,
        Self::Photos,
        Self::Files,
        Self::Text,
        Self::Pdf,
        Self::Terminal,
    ];
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Web => tr("shell-web"),
            Self::Mail => tr("shell-mail"),
            Self::Calendar => tr("shell-calendar"),
            Self::Music => tr("shell-music"),
            Self::Video => tr("shell-video"),
            Self::Photos => tr("shell-photos"),
            Self::Files => tr("shell-files"),
            Self::Text => tr("shell-text"),
            Self::Pdf => tr("shell-pdf-documents"),
            Self::Terminal => tr("shell-terminal"),
        }
    }
    /// The MIME types a choice is written for; the first decides the current one.
    #[must_use]
    pub fn types(self) -> &'static [&'static str] {
        match self {
            Self::Web => &[
                "x-scheme-handler/http",
                "x-scheme-handler/https",
                "text/html",
                "application/xhtml+xml",
            ],
            Self::Mail => &["x-scheme-handler/mailto"],
            Self::Calendar => &["text/calendar"],
            Self::Music => MUSIC_TYPES,
            Self::Video => VIDEO_TYPES,
            Self::Photos => &["image/jpeg", "image/png", "image/gif", "image/webp"],
            Self::Files => &["inode/directory"],
            Self::Text => &["text/plain", "text/markdown"],
            Self::Pdf => &["application/pdf"],
            Self::Terminal => &[],
        }
    }
}

const MUSIC_TYPES: &[&str] = &[
    "audio/mpeg",
    "audio/flac",
    "audio/x-flac",
    "audio/mp4",
    "audio/ogg",
    "audio/opus",
    "audio/x-opus+ogg",
    "audio/vnd.wave",
    "audio/x-wav",
    "audio/wav",
    "audio/aac",
    "audio/x-ms-wma",
];

const EARLIER_MUSIC_TYPES: &[&str] = &[
    "audio/mpeg",
    "audio/flac",
    "audio/ogg",
    "audio/x-wav",
    "audio/mp4",
];

// Every video type the shipped system list defaults to Video, the most common first.
const VIDEO_TYPES: &[&str] = &[
    "video/mp4",
    "video/webm",
    "video/x-matroska",
    "video/ogg",
    "video/3gpp",
    "video/3gpp2",
    "video/matroska",
    "video/mp2t",
    "video/mpeg",
    "video/quicktime",
    "video/vnd.avi",
    "video/x-flv",
    "video/x-m4v",
    "video/x-ms-wmv",
    "video/x-msvideo",
];

// Older Settings releases wrote a video player choice for these types only.
const EARLIER_VIDEO_TYPES: [&str; 4] = ["video/mp4", "video/webm", "video/x-matroska", "video/ogg"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    /// The desktop entry ID (`org.example.App.desktop`).
    pub id: String,
    pub name: String,
    /// The program alone, when the entry runs it without arguments (what a
    /// terminal choice needs).
    pub program: Option<String>,
    /// The entry's `Icon`, resolved through the icon theme when read.
    pub icon: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choices {
    pub current: BTreeMap<Kind, String>,
    pub apps: BTreeMap<Kind, Vec<App>>,
}

struct Entry {
    app: App,
    types: Vec<String>,
    terminal: bool,
    wm_class: Option<String>,
    path: PathBuf,
    // `X-Flatpak`: the Flatpak app ID this entry starts.
    flatpak: Option<String>,
    exec: Option<String>,
    // `Exec` takes files or URLs (`%f`, `%F`, `%u`, `%U`).
    files: bool,
    development: bool,
    icon: Option<String>,
}

// Parses the `[Desktop Entry]` group; `None` for hidden or non-app entries.
fn entry(id: &str, text: &str) -> Option<Entry> {
    entry_with_visibility(id, text, false)
}

fn entry_with_visibility(id: &str, text: &str, include_no_display: bool) -> Option<Entry> {
    if id == RETIRED_ASSISTANT_DESKTOP_ID {
        return None;
    }
    let mut group = false;
    let (mut name, mut exec, mut types, mut categories, mut wm_class, mut flatpak) =
        (None, None, Vec::new(), String::new(), None, None);
    let mut icon = None;
    let (mut application, mut hidden) = (false, false);
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            group = line == "[Desktop Entry]";
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| group) else {
            continue;
        };
        match key.trim() {
            "Type" => application = value.trim() == "Application",
            "Name" => name = Some(value.trim().to_owned()),
            "Exec" => exec = Some(value.trim().to_owned()),
            "Icon" => icon = Some(value.trim().to_owned()).filter(|icon| !icon.is_empty()),
            "MimeType" => {
                types = value
                    .split(';')
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned)
                    .collect();
            }
            "Categories" => value.clone_into(&mut categories),
            "StartupWMClass" => {
                wm_class = Some(value.trim().to_owned()).filter(|class| !class.is_empty());
            }
            "X-Flatpak" => {
                flatpak =
                    Some(value.trim().to_owned()).filter(|id| !id.is_empty() && id.len() <= 255);
            }
            "Hidden" => hidden |= value.trim() == "true",
            "NoDisplay" if !include_no_display => hidden |= value.trim() == "true",
            _ => {}
        }
    }
    if !application || hidden {
        return None;
    }
    let first = exec
        .as_deref()
        .and_then(|exec| exec.split_whitespace().next())
        .map(|word| word.trim_matches('"').to_owned());
    let program = exec.as_deref().and_then(|exec| {
        let words: Vec<&str> = exec
            .split_whitespace()
            .filter(|w| !w.starts_with('%'))
            .collect();
        (words.len() == 1 && !words[0].contains(['"', '\'', '$', '`'])).then(|| words[0].to_owned())
    });
    Some(Entry {
        app: App {
            id: id.to_owned(),
            name: name?.chars().filter(|c| !c.is_control()).take(64).collect(),
            program,
            icon: None,
        },
        icon,
        types,
        terminal: categories.split(';').any(|c| c == "TerminalEmulator"),
        wm_class,
        path: PathBuf::new(),
        flatpak,
        files: exec.as_deref().is_some_and(|exec| {
            exec.split_whitespace()
                .any(|w| matches!(w, "%f" | "%F" | "%u" | "%U"))
        }),
        development: categories
            .split(';')
            .any(|c| matches!(c, "Development" | "IDE")),
        exec: first,
    })
}

fn directories() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home.map(|h| h.join(".local/share")));
    let dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    data_home
        .into_iter()
        .chain(
            dirs.split(':')
                .map(PathBuf::from)
                .filter(|p| p.is_absolute()),
        )
        .map(|d| d.join("applications"))
        .collect()
}

/// Whether windows of `class` belong to a terminal.
#[must_use]
pub fn is_terminal(class: &str) -> bool {
    entries().iter().any(|entry| {
        entry.terminal
            && (entry.app.id.trim_end_matches(".desktop").eq_ignore_ascii_case(class)
                || entry
                    .wm_class
                    .as_deref()
                    .is_some_and(|known| known.eq_ignore_ascii_case(class)))
    })
}

fn entries() -> Vec<Entry> {
    let mut seen = std::collections::HashSet::new();
    let mut found = Vec::new();
    for directory in directories() {
        let Ok(listing) = std::fs::read_dir(&directory) else {
            continue;
        };
        let mut files: Vec<_> = listing
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "desktop"))
            .collect();
        files.sort();
        for path in files.into_iter().take(2000) {
            let Some(id) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
                continue;
            };
            // The first directory holding an ID wins, as in the spec.
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(mut entry) = std::fs::read_to_string(&path)
                .ok()
                .filter(|t| t.len() < 256 * 1024)
                .and_then(|t| entry(&id, &t))
            {
                entry.path = path;
                found.push(entry);
            }
        }
    }
    found
}

/// Every installed app by its ID without `.desktop`: its name, its icon and
/// whether it lists `mime`.
pub(crate) fn portal_app_index(
    mime: &str,
) -> std::collections::HashMap<String, (String, Option<PathBuf>, bool)> {
    entries()
        .into_iter()
        .map(|entry| {
            let id = entry.app.id.trim_end_matches(".desktop").to_owned();
            let icon = entry
                .icon
                .as_deref()
                .and_then(|icon| crate::icon_theme::lookup(icon, 32));
            let recommended = entry.types.iter().any(|kind| kind == mime);
            (id, (entry.app.name, icon, recommended))
        })
        .collect()
}

pub(crate) fn desktop_file(id: &str) -> Option<(PathBuf, Option<String>)> {
    if id.contains('/') || id.starts_with('.') || !id.ends_with(".desktop") {
        return None;
    }
    let path = directories()
        .into_iter()
        .map(|dir| dir.join(id))
        .find(|path| path.is_file())?;
    let entry = std::fs::read_to_string(&path)
        .ok()
        .filter(|text| text.len() < 256 * 1024)
        .and_then(|text| entry_with_visibility(id, &text, true))?;
    Some((path, entry.flatpak))
}

/// An installed app's localized name and icon, for a desktop entry ID such
/// as `dev.enzim.Music.desktop`. Hidden entries still name their app.
pub fn app_identity(id: &str) -> Option<(String, Option<PathBuf>)> {
    let (path, _) = desktop_file(id)?;
    let text = std::fs::read_to_string(path)
        .ok()
        .filter(|text| text.len() < 256 * 1024)?;
    let mut fields = BTreeMap::new();
    let mut group = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            group = line == "[Desktop Entry]";
        } else if group && let Some((key, value)) = line.split_once('=') {
            fields.entry(key.trim()).or_insert_with(|| value.trim());
        }
    }
    let name: String = enzimos_shell::i18n::desktop_text(&fields, "Name")?
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    let icon = fields
        .get("Icon")
        .filter(|icon| !icon.is_empty())
        .and_then(|icon| crate::icon_theme::lookup(icon, 48));
    (!name.trim().is_empty()).then_some((name, icon))
}

/// Maps lowercased StartupWMClass, or desktop ID fallback, to installed-entry metadata.
#[must_use]
pub fn by_window_class() -> std::collections::HashMap<String, (String, PathBuf, String)> {
    let mut index = std::collections::HashMap::new();
    for entry in entries() {
        let class = entry
            .wm_class
            .clone()
            .unwrap_or_else(|| entry.app.id.trim_end_matches(".desktop").to_owned());
        index
            .entry(class.to_lowercase())
            .or_insert((entry.app.id, entry.path, class));
    }
    index
}

/// A shown app as a parental app filter names it: its Flatpak ID, or the
/// absolute program its `Exec` starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launchable {
    pub id: String,
    pub name: String,
    pub flatpak: Option<String>,
    pub program: Option<PathBuf>,
}

#[must_use]
pub fn launchable() -> Vec<Launchable> {
    let mut found: Vec<Launchable> = Vec::new();
    for entry in entries() {
        let program = entry
            .exec
            .as_deref()
            .and_then(crate::parental::program_path);
        let item = Launchable {
            id: entry.app.id,
            name: entry.app.name,
            flatpak: entry.flatpak,
            program,
        };
        if (item.flatpak.is_some() || item.program.is_some())
            && !found
                .iter()
                .any(|known| known.flatpak == item.flatpak && known.program == item.program)
        {
            found.push(item);
        }
    }
    found.sort_by_key(|app| app.name.to_lowercase());
    found
}

/// The Flatpak app ID and program path of the desktop entry at `path`.
#[must_use]
pub fn identity(path: &std::path::Path) -> (Option<String>, Option<PathBuf>) {
    let id = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    match std::fs::read_to_string(path)
        .ok()
        .filter(|t| t.len() < 256 * 1024)
        .and_then(|text| entry(id, &text))
    {
        Some(entry) => (
            entry.flatpak,
            entry
                .exec
                .as_deref()
                .and_then(crate::parental::program_path),
        ),
        None => (None, None),
    }
}

/// The desktop entry an app ID names.
pub(crate) fn entry_path(id: &str) -> Option<std::path::PathBuf> {
    if id.is_empty() || id.contains('/') || id.starts_with('.') {
        return None;
    }
    directories()
        .into_iter()
        .map(|directory| directory.join(format!("{id}.desktop")))
        .find(|path| path.is_file())
}

/// The `Name` of an installed desktop entry, by ID with or without `.desktop`.
#[must_use]
pub fn name(id: &str) -> Option<String> {
    let id = if id.ends_with(".desktop") {
        id.to_owned()
    } else {
        format!("{id}.desktop")
    };
    if id.contains('/') || id.starts_with('.') {
        return None;
    }
    directories().into_iter().find_map(|directory| {
        let text = std::fs::read_to_string(directory.join(&id))
            .ok()
            .filter(|t| t.len() < 256 * 1024)?;
        entry(&id, &text).map(|entry| entry.app.name)
    })
}

/// The files and folders `xdg-mime query default` looks through: the
/// association lists in the configuration and data folders and the
/// applications folders whose entries it checks.
fn association_sources() -> Vec<std::path::PathBuf> {
    use std::path::PathBuf;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let config_home = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".config")));
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".local/share")));
    let split = |name: &str, default: &str| -> Vec<PathBuf> {
        std::env::var(name)
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| default.to_owned())
            .split(':')
            .map(PathBuf::from)
            .collect()
    };
    let lists: Vec<String> = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .filter(|desktop| !desktop.is_empty())
        .map(|desktop| format!("{}-mimeapps.list", desktop.to_lowercase()))
        .chain(["mimeapps.list".to_owned()])
        .collect();
    let mut paths = Vec::new();
    for dir in config_home
        .into_iter()
        .chain(split("XDG_CONFIG_DIRS", "/etc/xdg"))
    {
        paths.extend(lists.iter().map(|list| dir.join(list)));
        paths.push(dir);
    }
    for dir in data_home
        .into_iter()
        .chain(split("XDG_DATA_DIRS", "/usr/local/share:/usr/share"))
    {
        let applications = dir.join("applications");
        for name in lists
            .iter()
            .map(String::as_str)
            .chain(["defaults.list", "mimeinfo.cache"])
        {
            paths.push(applications.join(name));
        }
        paths.push(applications);
    }
    paths
}

/// Modification times of [`association_sources`]: a folder's time changes as
/// lists and entries are added to or removed from it, a list's as it is
/// edited.
fn association_stamp() -> Vec<Option<(i64, i64)>> {
    stamp_of(&association_sources())
}

fn stamp_of(paths: &[std::path::PathBuf]) -> Vec<Option<(i64, i64)>> {
    use std::os::unix::fs::MetadataExt;
    paths
        .iter()
        .map(|path| {
            std::fs::metadata(path)
                .ok()
                .map(|m| (m.mtime(), m.mtime_nsec()))
        })
        .collect()
}

type Associations = (
    Vec<Option<(i64, i64)>>,
    std::collections::HashMap<String, Option<String>>,
);

/// Caches MIME defaults until an association source changes to avoid repeated subprocess lookups.
fn query(mime: &str) -> Option<String> {
    static CACHE: std::sync::Mutex<Option<Associations>> = std::sync::Mutex::new(None);
    let stamp = association_stamp();
    if let Ok(mut cache) = CACHE.lock() {
        let (cached, answers) =
            cache.get_or_insert_with(|| (stamp.clone(), std::collections::HashMap::new()));
        if *cached != stamp {
            *cached = stamp;
            answers.clear();
        }
        if let Some(answer) = answers.get(mime) {
            return answer.clone();
        }
        let answer = query_now(mime);
        answers.insert(mime.to_owned(), answer.clone());
        return answer;
    }
    query_now(mime)
}

fn query_now(mime: &str) -> Option<String> {
    let out = std::process::Command::new("/usr/bin/timeout")
        .args(["--kill-after=1s", "5s"])
        .arg("xdg-mime")
        .args(["query", "default", mime])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let id = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (!id.is_empty() && id != RETIRED_ASSISTANT_DESKTOP_ID).then_some(id)
}

const INSTALLED_TERMINAL: &str = "/usr/lib/enzimos-desktop/apps/enzim-terminal";

/// The installed candidates and current choices (blocking); `terminal` is
/// the chosen program, empty for the installed one.
#[must_use]
pub fn read(terminal: &str) -> Choices {
    let _ = migrate_legacy_mimeapps();
    let all = entries();
    let mut choices = Choices::default();
    for kind in Kind::ALL {
        let mut apps: Vec<App> = all
            .iter()
            .filter(|e| {
                if kind == Kind::Terminal {
                    e.terminal && e.app.program.is_some()
                } else {
                    e.types.iter().any(|t| t == kind.types()[0])
                }
            })
            .map(|e| App {
                icon: e
                    .icon
                    .as_deref()
                    .and_then(|icon| crate::icon_theme::lookup(icon, 32)),
                ..e.app.clone()
            })
            .collect();
        let current = if kind == Kind::Terminal {
            // D-Bus-activated Settings can lack the session's terminal environment variable.
            let session_terminal = std::env::var("ENZUI_TERMINAL")
                .ok()
                .filter(|program| !program.is_empty())
                .unwrap_or_else(|| INSTALLED_TERMINAL.to_owned());
            let native_id = "dev.enzim.Terminal.desktop";
            if !apps.iter().any(|app| app.id == native_id)
                && let Some(native) = [session_terminal.as_str(), INSTALLED_TERMINAL]
                    .into_iter()
                    .find(|program| {
                        let path = Path::new(program);
                        path.is_absolute()
                            && path.ends_with("enzim-terminal")
                            && crate::desktop_preferences::valid_terminal(program)
                            && path.metadata().is_ok_and(|metadata| {
                                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
                            })
                    })
                && !apps.iter().any(|app| app.program.as_deref() == Some(native))
            {
                apps.push(App {
                    id: native_id.to_owned(),
                    name: Kind::Terminal.label().to_owned(),
                    program: Some(native.to_owned()),
                    icon: crate::icon_theme::lookup("dev.enzim.Terminal", 32),
                });
            }
            let program = if terminal.is_empty() {
                session_terminal.as_str()
            } else {
                terminal
            };
            let base = program.rsplit('/').next();
            apps.iter()
                .find(|a| {
                    a.program
                        .as_deref()
                        .is_some_and(|p| p == program || p.rsplit('/').next() == base)
                })
                .map(|a| a.id.clone())
        } else {
            query(kind.types()[0])
        };
        apps.sort_by_key(|a| a.name.to_lowercase());
        if let Some(current) = current {
            choices.current.insert(kind, current);
        }
        choices.apps.insert(kind, apps);
    }
    choices
}

/// Example installed apps for the Settings preview; icons resolve through the
/// icon theme when present.
#[must_use]
pub fn demo() -> Choices {
    let app = |id: &str, name: &str, icon: &str, program: Option<&str>| App {
        id: format!("{id}.desktop"),
        name: name.into(),
        program: program.map(str::to_owned),
        icon: crate::icon_theme::lookup(icon, 32),
    };
    let browser = app("dev.enzim.Browser", "Browser", "dev.enzim.Browser", None);
    let firefox = app("firefox", "Firefox", "firefox", None);
    let mail = app("dev.enzim.Mail", "Mail", "dev.enzim.Mail", None);
    let thunderbird = app(
        "org.mozilla.Thunderbird",
        "Thunderbird",
        "thunderbird",
        None,
    );
    let calendar = app(
        "dev.enzim.Calendar",
        "Calendar",
        "dev.enzim.Calendar",
        None,
    );
    let music = app(
        "dev.enzim.Music",
        "Music",
        "dev.enzim.Music",
        None,
    );
    let video = app(
        "dev.enzim.Video",
        "Video",
        "dev.enzim.Video",
        None,
    );
    let mpv = app("mpv", "mpv Media Player", "mpv", None);
    let vlc = app("vlc", "VLC media player", "vlc", None);
    let photos = app("dev.enzim.Photos", "Photos", "dev.enzim.Photos", None);
    let files = app(
        "dev.enzim.Files",
        "Files",
        "dev.enzim.Files",
        None,
    );
    let text = app("dev.enzim.Text", "Text", "dev.enzim.Text", None);
    let zed = app("dev.zed.Zed", "Zed", "zed", None);
    let terminal = app(
        "dev.enzim.Terminal",
        "Terminal",
        "dev.enzim.Terminal",
        Some("enzui-terminal"),
    );
    let foot = app("foot", "Foot", "foot", Some("foot"));
    let all = [
        (
            Kind::Web,
            vec![browser.clone(), firefox.clone()],
            Some(&browser),
        ),
        (
            Kind::Mail,
            vec![mail.clone(), thunderbird.clone()],
            Some(&mail),
        ),
        (
            Kind::Calendar,
            vec![calendar.clone(), thunderbird],
            Some(&calendar),
        ),
        (Kind::Music, vec![music.clone(), vlc.clone()], Some(&music)),
        (Kind::Video, vec![video.clone(), mpv, vlc], Some(&video)),
        (Kind::Photos, vec![photos.clone(), firefox], Some(&photos)),
        (Kind::Files, vec![files.clone()], Some(&files)),
        (Kind::Text, vec![text.clone(), zed], Some(&text)),
        (
            Kind::Terminal,
            vec![terminal.clone(), foot],
            Some(&terminal),
        ),
    ];
    let mut choices = Choices::default();
    for (kind, apps, current) in all {
        if let Some(current) = current {
            choices.current.insert(kind, current.id.clone());
        }
        choices.apps.insert(kind, apps);
    }
    choices
}

/// The type `enzimos-open-project` opens a project folder with; separate
/// from `inode/directory`, so ordinary folder opening never changes.
pub const PROJECT_TYPE: &str = "application/x-enzimos-project";

/// Installed development apps that open folders, and the current project
/// handler (blocking).
#[must_use]
pub fn project_handlers() -> (Option<String>, Vec<App>) {
    let mut apps: Vec<App> = entries()
        .into_iter()
        .filter(|e| e.development && e.files)
        .map(|e| e.app)
        .collect();
    apps.sort_by_key(|a| a.name.to_lowercase());
    (query(PROJECT_TYPE), apps)
}

/// Makes `id` this account's project handler (blocking).
pub fn set_project_handler(id: &str) -> Result<(), String> {
    if !id.ends_with(".desktop")
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return Err(tr("shell-unknown-application").into());
    }
    write_defaults(&[PROJECT_TYPE], id)
        .map_err(|_| tr("shell-the-project-handler-could-not-be-changed").into())
}

fn config_home() -> Option<std::path::PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".config"))
        })
}

/// The standard XDG user association list (`$XDG_CONFIG_HOME/mimeapps.list`),
/// shared by Settings, Files, and the desktop portal.
fn own_list() -> Option<std::path::PathBuf> {
    Some(config_home()?.join("mimeapps.list"))
}

/// Legacy desktop-specific list previously written by Settings.
fn legacy_list() -> Option<std::path::PathBuf> {
    Some(config_home()?.join("enzui-mimeapps.list"))
}

/// Moves defaults from the legacy `enzui-mimeapps.list` into `mimeapps.list`,
/// ahead of the applications already listed there: desktops read the legacy
/// list first, so this keeps the defaults in effect. The legacy list is then
/// renamed to a backup that desktops do not read.
pub fn migrate_legacy_mimeapps() -> std::io::Result<()> {
    let (Some(legacy), Some(target)) = (legacy_list(), own_list()) else {
        return Ok(());
    };
    migrate_legacy_mimeapps_in(&legacy, &target)
}

fn migrate_legacy_mimeapps_in(
    legacy: &std::path::Path,
    target: &std::path::Path,
) -> std::io::Result<()> {
    use enzui_core::atomic_state::save_atomic_raw;
    use std::{fs, io::ErrorKind};

    match fs::metadata(legacy) {
        Ok(meta) if !meta.is_file() => return Ok(()),
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    let target = &link_target(target)?;
    let _legacy_lock = brief_lock(legacy)?;
    let _target_lock = brief_lock(target)?;
    // Lossy, so stray bytes cannot leave the legacy list overriding every later choice.
    let legacy_text = match fs::read(legacy) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let legacy_defaults = default_values(&legacy_text);
    let legacy_removed = removed_values(&legacy_text);
    if !legacy_defaults.is_empty() || !legacy_removed.is_empty() {
        let mut current = match fs::read_to_string(target) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error),
        };
        let mut existing = default_values(&current);
        let target_removed = removed_values(&current);
        let mut changed = false;
        for (mime, ids) in &legacy_defaults {
            let removed = target_removed.get(mime).map_or(&[][..], Vec::as_slice);
            let later = existing.get(mime).map_or("", String::as_str);
            if let Some(merged) = merged_applications(ids, later, removed)
                && merged != later
            {
                current = with_defaults(&current, &[mime.as_str()], &merged);
                existing.insert(mime.clone(), merged);
                changed = true;
            }
        }
        for (mime, ids) in &legacy_removed {
            let active: Vec<&str> = existing
                .get(mime)
                .map(|v| {
                    v.split(';')
                        .map(str::trim)
                        .filter(|id| !id.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let already = target_removed.get(mime).map_or(&[][..], Vec::as_slice);
            let to_add: Vec<&str> = ids
                .iter()
                .map(String::as_str)
                .filter(|id| !active.contains(id) && !already.iter().any(|r| r == id))
                .collect();
            if !to_add.is_empty() {
                current = with_removed_associations(&current, mime, &to_add);
                changed = true;
            }
        }
        if changed {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            save_atomic_raw(target, current.as_bytes())?;
        }
    }
    fs::rename(legacy, unused_backup(legacy)?)
}

// Another writer holds a list only for a moment, so wait that long and no longer:
// this runs while the desktop starts.
fn brief_lock(path: &std::path::Path) -> std::io::Result<enzui_core::atomic_state::StateLock> {
    for _ in 0..20 {
        if let Some(lock) = enzui_core::atomic_state::StateLock::try_acquire(path)? {
            return Ok(lock);
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Err(std::io::ErrorKind::WouldBlock.into())
}

fn unused_backup(path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    for number in 0_u32.. {
        let mut name = path.as_os_str().to_owned();
        name.push(".bak");
        if number > 0 {
            name.push(format!(".{number}"));
        }
        match std::fs::symlink_metadata(&name) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(name.into()),
            Err(error) => return Err(error),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

/// Retires the Assistant association from the list managed by Settings.
pub fn retire_assistant_default() -> std::io::Result<()> {
    let _ = migrate_legacy_mimeapps();
    own_list().map_or(Ok(()), |path| retire_assistant_from(&path))
}

fn retire_assistant_from(path: &std::path::Path) -> std::io::Result<()> {
    use enzui_core::atomic_state::save_atomic_raw;
    use std::{fs, io::ErrorKind};

    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() => return Ok(()),
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    let _lock = brief_lock(path)?;
    let current = fs::read_to_string(path)?;
    let mut updated = String::with_capacity(current.len());
    let mut associations = false;
    for line in current.split_inclusive('\n') {
        let text = line.trim_end_matches(['\r', '\n']);
        if text.trim_start().starts_with('[') {
            associations = matches!(
                text.trim(),
                "[Default Applications]" | "[Added Associations]" | "[Removed Associations]"
            );
        }
        if associations
            && !text.trim_start().starts_with('#')
            && let Some((key, entries)) = text.split_once('=')
            && entries.split(';').any(retired_association)
        {
            let remaining: Vec<_> = entries
                .split(';')
                .filter(|id| !retired_association(id))
                .collect();
            if remaining.iter().any(|id| !id.trim().is_empty()) {
                updated.push_str(key);
                updated.push('=');
                updated.push_str(&remaining.join(";"));
                updated.push_str(line.strip_prefix(text).unwrap_or_default());
            }
        } else {
            updated.push_str(line);
        }
    }
    if updated != current {
        save_atomic_raw(path, updated.as_bytes())?;
    }
    Ok(())
}

fn retired_association(id: &str) -> bool {
    id.trim() == RETIRED_ASSISTANT_DESKTOP_ID
}

/// Extend earlier Settings choices without replacing individual file associations.
pub fn widen_media_choices() -> std::io::Result<()> {
    let _ = migrate_legacy_mimeapps();
    own_list().map_or(Ok(()), |path| widen_media_choices_in(&path))
}

fn widen_media_choices_in(path: &std::path::Path) -> std::io::Result<()> {
    use enzui_core::atomic_state::save_atomic_raw;
    use std::{fs, io::ErrorKind};

    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() => return Ok(()),
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    let _lock = brief_lock(path)?;
    let current = fs::read_to_string(path)?;
    let chosen = default_entries(&current);
    let mut updated = current.clone();
    for (previous, types) in [
        (EARLIER_VIDEO_TYPES.as_slice(), VIDEO_TYPES),
        (EARLIER_MUSIC_TYPES, MUSIC_TYPES),
    ] {
        let mut earlier = previous.iter().map(|mime| chosen.get(*mime));
        let Some(Some(id)) = earlier.next() else {
            continue;
        };
        if id.is_empty() || !earlier.all(|other| other == Some(id)) {
            continue;
        }
        let missing: Vec<_> = types
            .iter()
            .copied()
            .filter(|mime| !chosen.contains_key(*mime))
            .collect();
        if !missing.is_empty() {
            updated = with_defaults(&updated, &missing, id);
        }
    }
    if updated != current {
        save_atomic_raw(path, updated.as_bytes())?;
    }
    Ok(())
}

// The `[Default Applications]` entries of an association list, each with
// its first-listed application.
fn default_entries(text: &str) -> BTreeMap<String, String> {
    default_values(text)
        .into_iter()
        .map(|(mime, ids)| {
            let first = first_application(&ids).unwrap_or_default().to_owned();
            (mime, first)
        })
        .collect()
}

fn first_application(ids: &str) -> Option<&str> {
    ids.split(';').map(str::trim).find(|id| !id.is_empty())
}

// The `[Default Applications]` entries of an association list, each with its
// whole ordered application list.
fn default_values(text: &str) -> BTreeMap<String, String> {
    let mut entries = BTreeMap::new();
    let mut defaults = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            defaults = line == "[Default Applications]";
        } else if defaults
            && !line.starts_with('#')
            && let Some((mime, ids)) = line.split_once('=')
        {
            entries
                .entry(mime.trim().to_owned())
                .or_insert_with(|| ids.trim().to_owned());
        }
    }
    entries
}

fn removed_values(text: &str) -> BTreeMap<String, Vec<String>> {
    let mut entries: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut removed = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            removed = line == "[Removed Associations]";
        } else if removed
            && !line.starts_with('#')
            && let Some((mime, ids)) = line.split_once('=')
        {
            let list = entries.entry(mime.trim().to_owned()).or_default();
            for id in ids.split(';').map(str::trim).filter(|id| !id.is_empty()) {
                if !list.iter().any(|existing| existing == id) {
                    list.push(id.to_owned());
                }
            }
        }
    }
    entries
}

// `first`'s applications ahead of `later`'s, without repeats or removed ones.
fn merged_applications(first: &str, later: &str, removed: &[String]) -> Option<String> {
    first_application(first)?;
    let mut kept: Vec<&str> = Vec::new();
    for id in first.split(';').chain(later.split(';')).map(str::trim) {
        if !id.is_empty() && !kept.contains(&id) && !removed.iter().any(|other| other == id) {
            kept.push(id);
        }
    }
    (!kept.is_empty()).then(|| kept.join(";"))
}

// `text` without `id` among the removed applications of `types`.
fn without_removed(text: &str, types: &[&str], id: &str) -> String {
    let mut inside = false;
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        if line.trim_start().starts_with('[') {
            inside = line.trim() == "[Removed Associations]";
        }
        match line.split_once('=') {
            Some((mime, ids))
                if inside
                    && types.contains(&mime.trim())
                    && ids.split(';').any(|other| other.trim() == id) =>
            {
                let kept: Vec<_> = ids
                    .split(';')
                    .map(str::trim)
                    .filter(|other| !other.is_empty() && *other != id)
                    .collect();
                if !kept.is_empty() {
                    out.extend([mime, "=", &kept.join(";"), ";\n"]);
                }
            }
            _ => out.push_str(line),
        }
    }
    out
}

fn with_removed_associations(text: &str, mime: &str, add: &[&str]) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    let mut in_removed = false;
    let mut seen_section = false;
    let mut updated_mime = false;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            if in_removed && !updated_mime {
                out.extend([mime, "=", &add.join(";"), ";\n"]);
                updated_mime = true;
            }
            in_removed = trimmed == "[Removed Associations]";
            if in_removed {
                seen_section = true;
            }
            out.push_str(line);
        } else if in_removed
            && !trimmed.starts_with('#')
            && let Some((key, val)) = trimmed.split_once('=')
            && key.trim() == mime
        {
            let mut items: Vec<String> = val
                .split(';')
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .collect();
            for id in add {
                if !items.iter().any(|existing| existing == id) {
                    items.push((*id).to_owned());
                }
            }
            out.extend([mime, "=", &items.join(";"), ";\n"]);
            updated_mime = true;
        } else {
            out.push_str(line);
        }
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if !seen_section {
        out.push_str("[Removed Associations]\n");
    }
    if !updated_mime {
        out.extend([mime, "=", &add.join(";"), ";\n"]);
    }
    out
}

fn write_defaults(types: &[&str], id: &str) -> std::io::Result<()> {
    // While the legacy list remains, it overrides whatever is written here.
    migrate_legacy_mimeapps()?;
    let path = own_list().ok_or_else(|| std::io::Error::other("no configuration folder"))?;
    update_defaults(&path, types, id)
}

// The file a symlinked list points to, so that saving keeps the link.
fn link_target(path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_symlink() => std::fs::canonicalize(path),
        _ => Ok(path.to_owned()),
    }
}

fn update_defaults(path: &std::path::Path, types: &[&str], id: &str) -> std::io::Result<()> {
    use enzui_core::atomic_state::save_atomic_raw;
    use std::io::ErrorKind;

    let path = &link_target(path)?;
    let _lock = brief_lock(path)?;
    let current = match std::fs::read_to_string(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        result => result?,
    };
    let updated = with_defaults(&without_removed(&current, types, id), types, id);
    save_atomic_raw(path, updated.as_bytes())
}

/// `text` with each of `types` defaulting to `id` in [Default Applications];
/// every other line stays as it was.
fn with_defaults(text: &str, types: &[&str], id: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let header = lines
        .iter()
        .position(|line| line.trim() == "[Default Applications]");
    let start = match header {
        Some(index) => index + 1,
        None => {
            if lines.last().is_some_and(|line| !line.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push("[Default Applications]".to_owned());
            lines.len()
        }
    };
    let end = lines[start..]
        .iter()
        .position(|line| line.trim_start().starts_with('['))
        .map_or(lines.len(), |offset| start + offset);
    lines.splice(
        start..end,
        lines[start..end]
            .iter()
            .filter(|line| {
                let key = line.split('=').next().unwrap_or_default().trim();
                !types.contains(&key)
            })
            .cloned()
            .chain(types.iter().map(|mime| format!("{mime}={id}")))
            .collect::<Vec<_>>(),
    );
    lines.join("\n") + "\n"
}

/// Makes `id` the default for `kind`'s types (blocking).
pub fn set(kind: Kind, id: &str) -> Result<(), String> {
    if kind == Kind::Terminal
        || !id.ends_with(".desktop")
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return Err(tr("shell-unknown-application").into());
    }
    write_defaults(kind.types(), id)
        .map_err(|_| tr("shell-the-default-could-not-be-changed").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn music_choice_preserves_individual_overrides() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("mimeapps.list");
        let text = with_defaults(
            "[Default Applications]\naudio/aac=other.desktop;\n",
            EARLIER_MUSIC_TYPES,
            "player.desktop",
        );
        std::fs::write(&path, text).unwrap();
        widen_media_choices_in(&path).unwrap();
        let choices = default_entries(&std::fs::read_to_string(path).unwrap());
        assert_eq!(choices["audio/aac"], "other.desktop");
        assert_eq!(choices["audio/vnd.wave"], "player.desktop");
        assert_eq!(choices["audio/x-opus+ogg"], "player.desktop");
    }

    #[test]
    fn migration_keeps_the_defaults_in_effect_and_leaves_a_backup() {
        let folder = tempfile::tempdir().unwrap();
        let legacy = folder.path().join("enzui-mimeapps.list");
        let target = folder.path().join("mimeapps.list");
        let legacy_text = concat!(
            "[Default Applications]\n",
            "application/pdf=dev.enzim.Reader.desktop\n",
            "image/png=\n",
            "text/plain=dev.enzim.Text.desktop;org.example.Editor.desktop;\n",
            "[Added Associations]\n",
            "image/png=org.example.Viewer.desktop;\n",
        );
        std::fs::write(&legacy, legacy_text).unwrap();
        std::fs::write(
            &target,
            "[Default Applications]\napplication/pdf=dev.enzim.Browser.desktop\n",
        )
        .unwrap();

        migrate_legacy_mimeapps_in(&legacy, &target).unwrap();

        let migrated = concat!(
            "[Default Applications]\n",
            "application/pdf=dev.enzim.Reader.desktop;dev.enzim.Browser.desktop\n",
            "text/plain=dev.enzim.Text.desktop;org.example.Editor.desktop\n",
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), migrated);
        assert!(!legacy.exists());
        let backup = folder.path().join("enzui-mimeapps.list.bak");
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), legacy_text);

        migrate_legacy_mimeapps_in(&legacy, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), migrated);

        std::fs::write(&legacy, "[Default Applications]\n").unwrap();
        migrate_legacy_mimeapps_in(&legacy, &target).unwrap();
        assert!(!legacy.exists());
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), legacy_text);
    }

    #[test]
    fn migration_respects_removed_associations() {
        let folder = tempfile::tempdir().unwrap();
        let legacy = folder.path().join("enzui-mimeapps.list");
        let target = folder.path().join("mimeapps.list");
        std::fs::write(
            &legacy,
            concat!(
                "[Default Applications]\n",
                "image/png=dev.enzim.Photos.desktop;\n",
                "text/plain=dev.enzim.Text.desktop;org.example.Editor.desktop;\n",
                "[Removed Associations]\n",
                "video/mp4=org.example.OldPlayer.desktop;\n",
            ),
        )
        .unwrap();
        std::fs::write(
            &target,
            concat!(
                "[Default Applications]\n",
                "application/pdf=dev.enzim.Reader.desktop\n",
                "[Removed Associations]\n",
                "image/png=dev.enzim.Photos.desktop;\n",
                "text/plain=dev.enzim.Text.desktop;\n",
            ),
        )
        .unwrap();

        migrate_legacy_mimeapps_in(&legacy, &target).unwrap();

        let text = std::fs::read_to_string(&target).unwrap();
        let defaults = default_values(&text);
        assert_eq!(
            defaults.get("application/pdf").map(String::as_str),
            Some("dev.enzim.Reader.desktop")
        );
        assert!(
            !defaults.contains_key("image/png"),
            "removed sole handler must not be resurrected"
        );
        assert_eq!(
            defaults.get("text/plain").map(String::as_str),
            Some("org.example.Editor.desktop")
        );
        let removed = removed_values(&text);
        assert!(removed["image/png"].contains(&"dev.enzim.Photos.desktop".to_owned()));
        assert!(removed["text/plain"].contains(&"dev.enzim.Text.desktop".to_owned()));
        assert!(removed["video/mp4"].contains(&"org.example.OldPlayer.desktop".to_owned()));
    }

    #[test]
    fn linked_lists_stay_links_and_a_chosen_app_is_no_longer_removed() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name);
        std::fs::write(
            path("old"),
            b"[Default Applications]\ntext/plain=a.desktop\n#\xff\n",
        )
        .unwrap();
        std::fs::write(
            path("new"),
            "[Removed Associations]\ntext/plain=b.desktop;c.desktop;\n",
        )
        .unwrap();
        let (legacy, target) = (path("enzui-mimeapps.list"), path("mimeapps.list"));
        std::os::unix::fs::symlink(path("old"), &legacy).unwrap();
        std::os::unix::fs::symlink(path("new"), &target).unwrap();

        migrate_legacy_mimeapps_in(&legacy, &target).unwrap();
        update_defaults(&target, &["text/plain"], "b.desktop").unwrap();

        assert!(!legacy.is_symlink() && path("old").exists() && target.is_symlink());
        assert_eq!(
            std::fs::read_to_string(path("new")).unwrap(),
            "[Removed Associations]\ntext/plain=c.desktop;\n\n[Default Applications]\ntext/plain=b.desktop\n"
        );
    }

    #[test]
    fn retired_assistant_associations_are_removed_without_losing_other_defaults() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("enzui-mimeapps.list");
        let existing = concat!(
            "[Default Applications]\r\n",
            "text/plain=dev.enzim.Assistant.desktop;dev.enzim.Text.desktop;\r\n",
            "text/markdown=dev.enzim.Assistant.desktop\r\n",
            "[Added Associations]\n",
            "text/plain=dev.enzim.Text.desktop;dev.enzim.Assistant.desktop;\n",
            "[Custom]\n",
            "text/plain=dev.enzim.Assistant.desktop",
        );
        let expected = concat!(
            "[Default Applications]\r\n",
            "text/plain=dev.enzim.Text.desktop;\r\n",
            "[Added Associations]\n",
            "text/plain=dev.enzim.Text.desktop;\n",
            "[Custom]\n",
            "text/plain=dev.enzim.Assistant.desktop",
        );
        std::fs::write(&path, existing).unwrap();
        retire_assistant_from(&path).unwrap();
        retire_assistant_from(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
    }

    #[test]
    fn update_preserves_unreadable_defaults_and_serializes_writers() {
        use enzui_core::atomic_state::StateLock;

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("enzui-mimeapps.list");
        let types = &["text/plain"];
        let app = "dev.enzim.Text.desktop";

        std::fs::write(&path, [0xff]).unwrap();
        let error = update_defaults(&path, types, app).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(std::fs::read(&path).unwrap(), [0xff]);

        std::fs::remove_file(&path).unwrap();
        let lock = StateLock::acquire(&path).unwrap();
        let error = update_defaults(&path, types, app).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
        assert!(!path.exists());
        drop(lock);

        update_defaults(&path, types, app).unwrap();
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "[Default Applications]\ntext/plain=dev.enzim.Text.desktop\n"
        );
    }
}
