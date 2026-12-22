use super::{AppTarget, Category, Item, Target};
use enzimos_shell::i18n::tr;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

/// Where a program named without a path is looked for.
const PROGRAMS: [&str; 3] = ["/usr/local/bin", "/usr/bin", "/bin"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileIdentity {
    pub device: u64,
    pub inode: u64,
    pub size: u64,
    pub modified: (i64, i64),
}
impl FileIdentity {
    pub fn capture(path: &Path) -> Result<Self, String> {
        let metadata = fs::metadata(path).map_err(|_| tr("shell-item-is-no-longer-available"))?;
        if !metadata.is_file() && !metadata.is_dir() {
            return Err(tr("shell-unsupported-item-type").into());
        }
        Ok(Self::from_metadata(&metadata))
    }
    pub(crate) fn from_metadata(metadata: &fs::Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            size: metadata.size(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
        }
    }
    pub fn verify(&self, path: &Path) -> Result<(), String> {
        if &Self::capture(path)? == self {
            Ok(())
        } else {
            Err(tr("shell-item-changed-refresh-and-choose-it-again").into())
        }
    }
}
pub fn display_text(value: &str, limit: usize) -> String {
    value
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(limit)
        .collect()
}
// Apply OnlyShowIn/NotShowIn against the session's colon-separated XDG_CURRENT_DESKTOP.
pub(crate) fn shown_in(only: Option<&str>, not: Option<&str>, current: &str) -> bool {
    let current: Vec<&str> = current.split(':').filter(|name| !name.is_empty()).collect();
    let listed = |list: &str| {
        list.split(';').any(|name| {
            current
                .iter()
                .any(|desktop| desktop.eq_ignore_ascii_case(name.trim()))
        })
    };
    only.is_none_or(listed) && !not.is_some_and(listed)
}
#[derive(Default)]
struct SeenEditions {
    native: bool,
    flatpak: bool,
}

enum EntryPurpose<'a> {
    Catalogue {
        seen: &'a mut BTreeMap<String, SeenEditions>,
        search: bool,
    },
    Identity,
}

fn exec_accepts_files(exec: &str) -> bool {
    let mut chars = exec.chars();
    while let Some(ch) = chars.next() {
        if ch == '%' && matches!(chars.next(), Some('f' | 'F' | 'u' | 'U')) {
            return true;
        }
    }
    false
}

fn launcher_excluded(id: &str, fields: &BTreeMap<&str, &str>) -> bool {
    matches!(
        id,
        "dev.enzim.Welcome.desktop"
            | "dev.enzim.Welcome.autostart.desktop"
            | "dev.enzim.Recovery.desktop"
    ) || fields.get("Terminal") == Some(&"true")
}

fn desktop_entry(
    path: &Path,
    id: &str,
    purpose: EntryPurpose<'_>,
) -> Option<(Item, Option<PathBuf>, bool)> {
    if id == crate::default_apps::RETIRED_ASSISTANT_DESKTOP_ID {
        return None;
    }
    let identity = FileIdentity::capture(path).ok()?;
    if identity.size > 65536 {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(65537)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 65536 {
        return None;
    }
    let text = std::str::from_utf8(&bytes).ok()?;
    let fields = desktop_fields(text, "[Desktop Entry]");
    let flatpak = fields.contains_key("X-Flatpak");
    let (catalogue, search) = if let EntryPurpose::Catalogue { seen, search } = purpose {
        // A hidden entry masks later entries of its own edition.
        let editions = seen.entry(id.to_owned()).or_default();
        let seen = if flatpak {
            &mut editions.flatpak
        } else {
            &mut editions.native
        };
        if std::mem::replace(seen, true) {
            return None;
        }
        (true, search)
    } else {
        (false, false)
    };
    if fields.get("Type") != Some(&"Application")
        || fields.get("Hidden") == Some(&"true")
        || (catalogue && fields.get("NoDisplay") == Some(&"true"))
        || (search && launcher_excluded(id, &fields))
        || (!fields.contains_key("Exec") && fields.get("DBusActivatable") != Some(&"true"))
        || !shown_in(
            fields.get("OnlyShowIn").copied(),
            fields.get("NotShowIn").copied(),
            &std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "enzimOS:enzUI".into()),
        )
    {
        return None;
    }
    if let Some(value) = fields.get("TryExec") {
        let available = if Path::new(value).is_absolute() {
            Path::new(value).is_file()
        } else {
            PROGRAMS
                .iter()
                .any(|directory| Path::new(directory).join(value).is_file())
        };
        if !available {
            return None;
        }
    }
    // Parental controls: an app this account may not start is not offered.
    if !crate::parental::entry_allowed(path) {
        return None;
    }
    let title = display_text(crate::i18n::desktop_text(&fields, "Name")?, 128);
    if title.is_empty() {
        return None;
    }
    let comment = display_text(
        crate::i18n::desktop_text(&fields, "Comment")
            .unwrap_or_else(|| tr("shell-installed-application")),
        256,
    );
    let search_terms = [
        crate::i18n::desktop_text(&fields, "Keywords"),
        fields.get("Keywords").copied(),
        crate::i18n::desktop_text(&fields, "GenericName"),
        fields.get("Name").copied(),
    ];
    let search_terms = search_terms
        .into_iter()
        .flatten()
        .map(|term| display_text(&unescape_value(term), 512))
        .collect::<Vec<_>>()
        .join(" ");
    let image = fields
        .get("Icon")
        .and_then(|icon| crate::icon_theme::lookup(icon, 48));
    let program = fields
        .get("Exec")
        .and_then(|exec| exec.split_whitespace().next())
        .map(PathBuf::from)
        .filter(|program| program.is_absolute());
    let actions = desktop_actions(text, fields.get("Actions").copied(), path, &identity);
    let mut item = Item::new(
        if flatpak {
            format!("app:flatpak/{id}")
        } else {
            format!("app:desktop/{id}")
        },
        Category::Apps,
        title,
        comment,
        tr("shell-open"),
        "app-window",
        Some(Target::App(AppTarget::Desktop {
            path: path.to_owned(),
            identity,
        })),
    )
    .with_image(image);
    if !search_terms.trim().is_empty() {
        item = item.with_app_search_terms(&search_terms);
    }
    item.theme_icon = fields.get("Icon").map(|icon| (*icon).to_owned());
    item.actions = actions;
    if fields.get("DBusActivatable") == Some(&"true")
        || fields
            .get("Exec")
            .is_some_and(|exec| exec_accepts_files(exec))
    {
        item.file_target = match &item.target {
            Some(Target::App(target)) => Some(target.clone()),
            _ => None,
        };
    }
    Some((item, program, flatpak))
}
/// Re-resolve the same launcher when a desktop-file update replaced it.
pub fn refresh_dock_target(app: AppTarget) -> Result<AppTarget, String> {
    let AppTarget::Desktop { path, identity } = &app else {
        return Ok(app);
    };
    let Err(stale) = identity.verify(path) else {
        return Ok(app);
    };
    match read_dock_entry(path).and_then(|entry| entry.target) {
        Some(Target::App(target)) => Ok(target),
        _ => Err(stale),
    }
}

/// Re-resolve an offered action if its ID and visible name still agree.
pub fn refresh_dock_action(action: super::EntryAction) -> Result<super::EntryAction, String> {
    let Err(stale) = action.identity.verify(&action.path) else {
        return Ok(action);
    };
    read_dock_entry(&action.path)
        .and_then(|entry| {
            entry
                .actions
                .into_iter()
                .find(|fresh| fresh.id == action.id && fresh.name == action.name)
        })
        .ok_or(stale)
}

pub(crate) fn read_dock_entry(path: &Path) -> Option<Item> {
    let id = path.file_name()?.to_str()?;
    desktop_entry(
        path,
        id,
        EntryPurpose::Catalogue {
            seen: &mut BTreeMap::new(),
            search: false,
        },
    )
    .map(|(item, ..)| item)
}

/// The actions an entry lists in `Actions`, each with a name in its own section.
fn desktop_actions(
    text: &str,
    listed: Option<&str>,
    path: &Path,
    identity: &FileIdentity,
) -> Vec<super::EntryAction> {
    let Some(listed) = listed else {
        return Vec::new();
    };
    let mut sections: std::collections::BTreeMap<&str, std::collections::BTreeMap<&str, &str>> =
        std::collections::BTreeMap::new();
    let mut current = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            current = line
                .strip_prefix("[Desktop Action ")
                .and_then(|rest| rest.strip_suffix(']'));
            continue;
        }
        let Some(section) = current else { continue };
        if line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            sections
                .entry(section)
                .or_default()
                .entry(key.trim())
                .or_insert_with(|| value.trim());
        }
    }
    listed
        .split(';')
        .map(str::trim)
        .filter(|id| {
            !id.is_empty()
                && id.len() <= 64
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        })
        .filter_map(|id| {
            let fields = sections.get(id)?;
            let name = display_text(crate::i18n::desktop_text(fields, "Name")?, 64);
            (!name.is_empty()).then(|| super::EntryAction {
                id: id.to_owned(),
                name,
                icon: fields.get("Icon").map(|icon| (*icon).to_owned()),
                path: path.to_owned(),
                identity: identity.clone(),
            })
        })
        .take(8)
        .collect()
}

pub(crate) fn desktop_fields<'a>(text: &'a str, header: &str) -> BTreeMap<&'a str, &'a str> {
    let mut fields = BTreeMap::new();
    let mut active = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            active = line == header;
        } else if active
            && !line.starts_with('#')
            && let Some((key, value)) = line.split_once('=')
        {
            fields.entry(key.trim()).or_insert_with(|| value.trim());
        }
    }
    fields
}

/// Resolves an action's `Exec` into arguments without passing it through a shell.
pub(crate) fn action_command(path: &Path, action: &str) -> Option<Vec<String>> {
    let text = fs::read_to_string(path).ok()?;
    let entry = desktop_fields(&text, "[Desktop Entry]");
    let action = desktop_fields(&text, &format!("[Desktop Action {action}]"));
    let words = exec_words(&unescape_value(action.get("Exec")?))?;
    let name = unescape_value(crate::i18n::desktop_text(&entry, "Name").unwrap_or_default());
    let icon = entry.get("Icon").map(|icon| unescape_value(icon));
    let mut args = Vec::new();
    let mut file_code = false;
    for (index, word) in words.iter().enumerate() {
        if index > 0 && word == "%i" {
            if let Some(icon) = icon.as_ref().filter(|icon| !icon.is_empty()) {
                args.extend(["--icon".to_owned(), icon.clone()]);
            }
            continue;
        }
        let mut expanded = String::new();
        let mut removed = false;
        let mut chars = word.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                expanded.push(c);
                continue;
            }
            let code = chars.next()?;
            if code == '%' {
                expanded.push('%');
                continue;
            }
            if index == 0 {
                return None;
            }
            match code {
                'c' => expanded.push_str(&name),
                'k' => expanded.push_str(path.to_str()?),
                'f' | 'F' | 'u' | 'U' => {
                    if std::mem::replace(&mut file_code, true)
                        || (matches!(code, 'F' | 'U') && word.len() != 2)
                    {
                        return None;
                    }
                    removed = true;
                }
                'd' | 'D' | 'n' | 'N' | 'v' | 'm' => removed = true,
                _ => return None,
            }
        }
        if !removed || !expanded.is_empty() {
            args.push(expanded);
        }
    }
    args.first()
        .is_some_and(|program| !program.is_empty() && !program.contains('='))
        .then_some(args)
}

// The string-value escapes the specification applies before `Exec` quoting.
fn unescape_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn exec_words(exec: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut chars = exec.trim().chars().peekable();
    while chars.peek().is_some() {
        let mut word = String::new();
        let mut quoted = false;
        while let Some(c) = chars.next() {
            match c {
                '"' => quoted = !quoted,
                '\\' if quoted => word.push(chars.next()?),
                c if c.is_whitespace() && !quoted => break,
                c => word.push(c),
            }
        }
        if quoted {
            return None;
        }
        words.push(word);
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
    }
    Some(words)
}

pub fn scan(root: &Path, directories: &[PathBuf]) -> Vec<Item> {
    scan_if_changed(
        root,
        directories,
        &std::sync::atomic::AtomicBool::new(false),
        false,
    )
}
pub fn scan_cancellable(
    root: &Path,
    directories: &[PathBuf],
    cancel: &std::sync::atomic::AtomicBool,
) -> Vec<Item> {
    scan_if_changed(root, directories, cancel, true)
}

/// Everything a scan reads, cheap enough to compare before each one.
#[derive(PartialEq)]
struct Sources {
    root: PathBuf,
    language: String,
    filter: Option<crate::parental::AppFilter>,
    theme: String,
    icons: u64,
    files: Vec<(PathBuf, Option<FileIdentity>)>,
}

impl Sources {
    fn read(root: &Path, directories: &[PathBuf]) -> Self {
        let mut paths: Vec<PathBuf> = crate::catalog::APPS
            .iter()
            .map(|app| crate::catalog::executable(root, app.id))
            .collect();
        for directory in directories.iter().take(8) {
            paths.push(directory.clone());
            let mut entries: Vec<_> = fs::read_dir(directory)
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .take(4096)
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "desktop"))
                .collect();
            entries.sort();
            paths.append(&mut entries);
        }
        paths.extend(PROGRAMS.map(PathBuf::from));
        let theme = crate::icon_theme::current();
        paths.extend(crate::icon_theme::watched(&theme));
        Self {
            root: root.to_owned(),
            language: enzimos_shell::i18n::current().locale().to_string(),
            filter: crate::parental::current(),
            theme,
            icons: crate::icon_theme::generation(),
            files: paths
                .into_iter()
                .map(|path| {
                    let identity = fs::metadata(&path)
                        .ok()
                        .map(|metadata| FileIdentity::from_metadata(&metadata));
                    (path, identity)
                })
                .collect(),
        }
    }
}

fn scan_if_changed(
    root: &Path,
    directories: &[PathBuf],
    cancel: &std::sync::atomic::AtomicBool,
    search: bool,
) -> Vec<Item> {
    use std::sync::{Mutex, PoisonError};
    struct Last {
        sources: Sources,
        revision: u64,
        items: [Option<Vec<Item>>; 2],
    }
    static LAST: Mutex<Option<Last>> = Mutex::new(None);
    let lock = || LAST.lock().unwrap_or_else(PoisonError::into_inner);
    let mut sources = Sources::read(root, directories);
    let revision = {
        let mut last = lock();
        match last.as_ref() {
            Some(last) if last.sources == sources => {
                if let Some(items) = &last.items[usize::from(search)] {
                    return items.clone();
                }
                last.revision
            }
            _ => {
                crate::icon_theme::refresh();
                sources.icons = crate::icon_theme::generation();
                let revision = last.as_ref().map_or(0, |last| last.revision + 1);
                *last = Some(Last {
                    sources,
                    revision,
                    items: [None, None],
                });
                revision
            }
        }
    };
    let items = scan_catalogue(root, directories, cancel, search);
    if !cancel.load(std::sync::atomic::Ordering::Acquire)
        && let Some(last) = lock().as_mut()
        && last.revision == revision
    {
        last.items[usize::from(search)] = Some(items.clone());
    }
    items
}

fn scan_catalogue(
    root: &Path,
    directories: &[PathBuf],
    cancel: &std::sync::atomic::AtomicBool,
    search: bool,
) -> Vec<Item> {
    let mut result = Vec::new();
    let mut native = Vec::new();
    let mut twins = BTreeSet::new();
    let mut absent = Vec::new();
    for app in crate::catalog::APPS {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return result;
        }
        let executable = crate::catalog::executable(root, app.id);
        if !crate::parental::program_allowed(&executable) {
            continue;
        }
        let installed = executable.is_file();
        if let Some(metadata) = fs::metadata(&executable).ok().filter(|_| installed) {
            native.push((result.len(), (metadata.dev(), metadata.ino()), app.icon));
            twins.extend(crate::catalog::desktop_id(app.id).map(|id| format!("{id}.desktop")));
        } else if let Some(id) = crate::catalog::desktop_id(app.id) {
            absent.push((result.len(), format!("{id}.desktop")));
        }
        result.push(
            Item::new(
                format!("app:{}", app.id),
                Category::Apps,
                app.display_name(),
                if installed {
                    app.display_description()
                } else {
                    tr("shell-not-installed-in-this-desktop")
                },
                tr("shell-open"),
                app.icon,
                installed.then(|| Target::App(AppTarget::Prepared(app.id.into()))),
            )
            .with_image(app.themed_icon(48)),
        );
    }
    let mut seen = BTreeMap::new();
    let mut flatpaks = Vec::new();
    let mut inspected = 0;
    for directory in directories.iter().take(8) {
        let Ok(entries) = fs::read_dir(directory) else {
            continue;
        };
        let mut paths = entries
            .filter_map(Result::ok)
            .take(4096)
            .map(|entry| entry.path())
            .collect::<Vec<_>>();
        paths.sort();
        for path in paths {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                return result;
            }
            inspected += 1;
            if inspected > 8192 || result.len() >= 2048 {
                return result;
            }
            if path
                .extension()
                .is_none_or(|extension| extension != "desktop")
            {
                continue;
            }
            let Some(id) = path
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|id| id.len() <= 220)
            else {
                continue;
            };
            let Some((mut item, program, flatpak)) = desktop_entry(
                &path,
                id,
                EntryPurpose::Catalogue {
                    seen: &mut seen,
                    search,
                },
            ) else {
                continue;
            };
            if flatpak && twins.contains(id) {
                tr("shell-flatpak-version").clone_into(&mut item.subtitle);
            }
            // Match native apps by executable identity so installed metadata preserves their
            // native launch route.
            let file = program
                .and_then(|program| fs::metadata(program).ok())
                .map(|m| (m.dev(), m.ino()));
            if let Some(position) = native
                .iter()
                .position(|(_, identity, _)| Some(*identity) == file)
            {
                let (index, _, icon) = native.remove(position);
                let builtin = &result[index];
                item.id.clone_from(&builtin.id);
                item.icon = icon.into();
                item.target.clone_from(&builtin.target);
                result[index] = item;
                continue;
            }
            if flatpak {
                flatpaks.push(result.len());
            }
            result.push(item);
        }
    }
    // Label the Flatpak copy so it is distinct from the native entry in name-only results.
    for index in flatpaks {
        if let Some(name) = result[index].id.strip_prefix("app:flatpak/") {
            let old_id = format!("app:desktop/{name}");
            if result.iter().all(|item| item.id != old_id) {
                result[index].legacy_dock_pin = Some(old_id);
            }
        }
        if result.iter().enumerate().any(|(other, item)| {
            other != index && item.target.is_some() && item.title == result[index].title
        }) {
            let title = format!("{} ({})", result[index].title, tr("shell-flatpak-version"));
            result[index] = result[index].clone().retitled(title);
        }
    }
    without_absent_twins(result, &absent, &seen)
}
fn without_absent_twins(
    mut result: Vec<Item>,
    absent: &[(usize, String)],
    seen: &BTreeMap<String, SeenEditions>,
) -> Vec<Item> {
    let mut drop: Vec<usize> = absent
        .iter()
        .filter(|(_, id)| seen.contains_key(id))
        .map(|(index, _)| *index)
        .collect();
    drop.sort_unstable();
    for index in drop.into_iter().rev() {
        result.remove(index);
    }
    result
}
/// Resolves desktop metadata for an executable, caching per file for the process lifetime.
pub fn app_for_executable(executable: &Path) -> Option<(String, Option<PathBuf>, PathBuf)> {
    use std::sync::{Mutex, OnceLock};
    type Found = Option<(String, Option<PathBuf>, PathBuf)>;
    static CACHE: OnceLock<Mutex<std::collections::HashMap<(u64, u64), Found>>> = OnceLock::new();
    let meta = fs::metadata(executable).ok()?;
    let key = (meta.dev(), meta.ino());
    let cache = CACHE.get_or_init(Default::default);
    if let Some(found) = cache.lock().ok()?.get(&key) {
        return found.clone();
    }
    let found = find_app_for_executable(executable, &directories());
    if let Ok(mut cache) = cache.lock() {
        cache.insert(key, found.clone());
    }
    found
}

fn find_app_for_executable(
    executable: &Path,
    directories: &[PathBuf],
) -> Option<(String, Option<PathBuf>, PathBuf)> {
    let meta = fs::metadata(executable).ok()?;
    let key = (meta.dev(), meta.ino());
    let name = executable.file_name()?.to_owned();
    let resolve = |program: &str| -> Option<PathBuf> {
        let path = Path::new(program);
        if path.is_absolute() {
            return Some(path.to_owned());
        }
        PROGRAMS
            .iter()
            .map(|dir| Path::new(dir).join(program))
            .find(|p| p.is_file())
    };
    let mut by_name = None;
    let mut found = None;
    'scan: for directory in directories.iter().take(8) {
        let Ok(entries) = fs::read_dir(directory) else {
            continue;
        };
        for path in entries.filter_map(Result::ok).take(4096).map(|e| e.path()) {
            if path.extension().is_none_or(|ext| ext != "desktop") {
                continue;
            }
            let Some(id) = path
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|id| id.len() <= 220)
            else {
                continue;
            };
            let Some((item, ..)) = desktop_entry(&path, id, EntryPurpose::Identity) else {
                continue;
            };
            let Some(program) = exec_program(&path).and_then(|p| resolve(&p)) else {
                continue;
            };
            let same = fs::metadata(&program).is_ok_and(|m| (m.dev(), m.ino()) == key);
            if same {
                found = Some((item.title, item.image, path));
                break 'scan;
            }
            if by_name.is_none() && program.file_name() == Some(name.as_os_str()) {
                by_name = Some((item.title, item.image, path));
            }
        }
    }
    found.or(by_name)
}

// The program an entry runs: the first word of `Exec`, past an `env` prefix.
fn exec_program(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let exec = text
        .lines()
        .skip_while(|line| line.trim() != "[Desktop Entry]")
        .find_map(|line| line.trim().strip_prefix("Exec="))?;
    let mut words = exec.split_whitespace();
    let mut program = words.next()?;
    if program == "env" || program.ends_with("/env") {
        program = words.find(|word| !word.contains('='))?;
    }
    Some(program.trim_matches('"').to_owned())
}

/// Resolves a running app ID through its desktop entry, then the icon theme.
pub fn icon_for_app_id(id: &str) -> Option<PathBuf> {
    icon_for_app_id_at(id, 48, 48)
}

pub(crate) fn icon_for_app_id_at(id: &str, size: u32, pixels: u32) -> Option<PathBuf> {
    let id = id.trim();
    if id.is_empty() || id.len() > 200 || id.contains(['/', '\0']) || id.starts_with('.') {
        return None;
    }
    let lower = id.to_lowercase();
    let candidates = [id, lower.as_str()];
    directories()
        .iter()
        .flat_map(|dir| {
            candidates
                .iter()
                .map(move |name| dir.join(format!("{name}.desktop")))
        })
        .filter(|path| path.is_file())
        .find_map(|path| {
            let file = path.file_name()?.to_str()?.to_owned();
            let item = desktop_entry(&path, &file, EntryPurpose::Identity)?.0;
            crate::icon_theme::lookup_for_output(item.theme_icon.as_deref()?, size, pixels)
        })
        .or_else(|| {
            candidates
                .iter()
                .find_map(|name| crate::icon_theme::lookup_for_output(name, size, pixels))
        })
}
/// A running app ID's display name from its desktop entry, when one exists.
pub fn name_for_app_id(id: &str) -> Option<String> {
    let id = id.trim();
    if id.is_empty() || id.len() > 200 || id.contains(['/', '\0']) || id.starts_with('.') {
        return None;
    }
    let lower = id.to_lowercase();
    let candidates = [id, lower.as_str()];
    directories()
        .iter()
        .flat_map(|dir| {
            candidates
                .iter()
                .map(move |name| dir.join(format!("{name}.desktop")))
        })
        .filter(|path| path.is_file())
        .find_map(|path| {
            let file = path.file_name()?.to_str()?.to_owned();
            Some(desktop_entry(&path, &file, EntryPurpose::Identity)?.0.title)
        })
        .filter(|name| !name.trim().is_empty())
}
/// A running app's name and icon for shell views that redraw every frame:
/// resolved from its desktop entry once per app ID, then cached. Refreshed
/// with [`crate::icon_theme::generation`] so a theme change re-resolves.
pub fn app_identity(id: &str) -> (Option<String>, Option<PathBuf>) {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    type Cache = (u64, HashMap<String, (Option<String>, Option<PathBuf>)>);
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let generation = crate::icon_theme::generation();
    let mut cache = CACHE
        .get_or_init(|| Mutex::new((generation, HashMap::new())))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if cache.0 != generation {
        *cache = (generation, HashMap::new());
    }
    if cache.1.len() > 256 {
        cache.1.clear();
    }
    cache
        .1
        .entry(id.to_owned())
        .or_insert_with(|| (name_for_app_id(id), icon_for_app_id(id)))
        .clone()
}
/// Returns true when the desktop entry declares `SingleMainWindow=true`.
pub fn single_main_window(path: &Path) -> bool {
    let Ok(identity) = FileIdentity::capture(path) else {
        return false;
    };
    if identity.size > 65536 {
        return false;
    }
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    let mut active = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            active = line == "[Desktop Entry]";
        } else if active
            && line
                .split_once('=')
                .is_some_and(|(k, v)| k.trim() == "SingleMainWindow" && v.trim() == "true")
        {
            return true;
        }
    }
    false
}

/// Returns true when the target application declares `SingleMainWindow=true`.
pub fn app_single_main_window(app: &AppTarget) -> bool {
    match app {
        AppTarget::Desktop { path, .. } => single_main_window(path),
        AppTarget::Prepared(id) => installed_entry(crate::catalog::desktop_id(id).unwrap_or(id))
            .is_some_and(|path| single_main_window(&path)),
    }
}

/// Returns the validated desktop-entry bus name for DBusActivatable entries.
pub fn dbus_activatable(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?.strip_suffix(".desktop")?;
    let valid = name.len() <= 255
        && name.split('.').count() >= 2
        && name.split('.').all(|part| {
            !part.is_empty()
                && !part.starts_with(|c: char| c.is_ascii_digit())
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        });
    if !valid || FileIdentity::capture(path).ok()?.size > 65536 {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    let mut active = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            active = line == "[Desktop Entry]";
        } else if active
            && line
                .split_once('=')
                .is_some_and(|(k, v)| k.trim() == "DBusActivatable" && v.trim() == "true")
        {
            return Some(name.to_owned());
        }
    }
    None
}
/// Application folders in XDG precedence: the data home, then each
/// `XDG_DATA_DIRS` entry (Flatpak's exports among them).
pub fn directories() -> Vec<PathBuf> {
    directories_from(
        std::env::var_os("HOME"),
        std::env::var_os("XDG_DATA_HOME"),
        std::env::var_os("XDG_DATA_DIRS"),
    )
}

fn directories_from(
    home: Option<std::ffi::OsString>,
    data_home: Option<std::ffi::OsString>,
    data_dirs: Option<std::ffi::OsString>,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    match data_home
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        Some(path) => roots.push(path),
        None => roots.extend(home.map(|home| PathBuf::from(home).join(".local/share"))),
    }
    let user_data = roots.first().cloned();
    let dirs: Vec<PathBuf> = data_dirs
        .map(|dirs| {
            std::env::split_paths(&dirs)
                .filter(|path| path.is_absolute())
                .collect()
        })
        .filter(|dirs: &Vec<PathBuf>| !dirs.is_empty())
        .unwrap_or_else(|| {
            vec![
                PathBuf::from("/usr/local/share"),
                PathBuf::from("/usr/share"),
            ]
        });
    roots.extend(dirs.into_iter().take(32));
    // A first user install can create these after the login environment was built.
    if let Some(flatpak_user) = std::env::var_os("FLATPAK_USER_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        roots.push(flatpak_user.join("exports/share"));
    }
    if let Some(data) = user_data {
        roots.push(data.join("flatpak/exports/share"));
    }
    roots.push(PathBuf::from("/var/lib/flatpak/exports/share"));
    let mut paths = Vec::new();
    for root in roots {
        let path = root.join("applications");
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

/// The installed desktop entry for `id` (a desktop id without `.desktop`),
/// found in the same order as the catalogue reads entries.
pub fn installed_entry(id: &str) -> Option<PathBuf> {
    directories()
        .into_iter()
        .map(|directory| directory.join(format!("{id}.desktop")))
        .find(|path| path.is_file())
}

// Desktop IDs, Flatpak IDs and explicit WM classes identify apps; titles do not.
pub(crate) fn application_ids(path: &Path) -> Vec<String> {
    let mut result = Vec::new();
    if let Some(stem) = path.file_stem().and_then(|v| v.to_str()) {
        result.push(stem.to_owned());
    }
    let Ok(file) = fs::File::open(path) else {
        return result;
    };
    let mut text = String::new();
    if file.take(65537).read_to_string(&mut text).is_err() || text.len() > 65536 {
        return result;
    }
    let mut active = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            active = line == "[Desktop Entry]";
            continue;
        }
        if active
            && let Some((key, value)) = line.split_once('=')
            && matches!(key, "StartupWMClass" | "X-Flatpak")
            && !value.is_empty()
            && value.len() <= 256
        {
            result.push(value.to_owned());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalogue_behaviour() {
        {
            let root = tempfile::tempdir().unwrap();
            let user = root.path().join("user");
            let system = root.path().join("system");
            fs::create_dir_all(&user).unwrap();
            fs::create_dir_all(&system).unwrap();
            fs::write(
                user.join("hidden.desktop"),
                "[Desktop Entry]\nType=Application\nHidden=true\nName=Private\nExec=false\n",
            )
            .unwrap();
            fs::write(
                system.join("hidden.desktop"),
                "[Desktop Entry]\nType=Application\nName=System\nExec=false\n",
            )
            .unwrap();
            fs::write(system.join("visible.desktop"), "[Desktop Entry]\nType=Application\nName=Visible\nComment=Description\nExec=sh -c 'not executed'\n[Desktop Action Other]\nName=Other\n").unwrap();
            let background = root.path().join("background-host");
            fs::write(&background, "fixture executable identity").unwrap();
            let background_entry = user.join("background.desktop");
            fs::write(&background_entry, format!("[Desktop Entry]\nType=Application\nNoDisplay=true\nName=Background service\nExec={} settings\n", background.display())).unwrap();
            for (id, flags) in [
                ("dev.enzim.Welcome.desktop", ""),
                ("dev.enzim.Recovery.desktop", ""),
                ("htop.desktop", "Terminal=true"),
                ("other-desktop.desktop", "OnlyShowIn=OtherDesktop;"),
            ] {
                fs::write(
                    system.join(id),
                    format!(
                        "[Desktop Entry]\nType=Application\nName=Excluded\nExec=false\n{flags}\n"
                    ),
                )
                .unwrap();
            }
            let items = scan_cancellable(
                root.path(),
                &[user.clone(), system.clone()],
                &std::sync::atomic::AtomicBool::new(false),
            );
            let external: Vec<_> = items
                .iter()
                .filter(|i| i.id.starts_with("app:desktop/"))
                .collect();
            assert_eq!(external.len(), 1);
            assert_eq!(external[0].title, "Visible");
            let identity = find_app_for_executable(&background, &[user, system.clone()]).unwrap();
            assert_eq!(identity.0, "Background service");
            assert_eq!(identity.2, background_entry);
            let home = root.path().join("new-account");
            let directories = directories_from(
                Some(home.clone().into_os_string()),
                None,
                Some(system.into_os_string()),
            );
            let exported = home.join(".local/share/flatpak/exports/share/applications");
            assert!(
                !scan(root.path(), &directories)
                    .iter()
                    .any(|item| item.title == "New Flatpak")
            );
            fs::create_dir_all(&exported).unwrap();
            fs::write(exported.join("org.example.New.desktop"), "[Desktop Entry]\nType=Application\nName=New Flatpak\nExec=flatpak run org.example.New\n").unwrap();
            assert!(
                scan(root.path(), &directories)
                    .iter()
                    .any(|item| item.title == "New Flatpak")
            );

            assert!(matches!(
                external[0].target,
                Some(Target::App(AppTarget::Desktop { .. }))
            ));
        }
        // Exercise both discovery orders so neither duplicate name masks the other entry.
        {
            let root = tempfile::tempdir().unwrap();
            let bin = root.path().join(".build/apps/bin");
            fs::create_dir_all(&bin).unwrap();
            fs::write(bin.join("enzim-files"), "").unwrap();
            let flatpak = root.path().join("flatpak");
            let native = root.path().join("native");
            fs::create_dir_all(&flatpak).unwrap();
            fs::create_dir_all(&native).unwrap();
            fs::write(
                flatpak.join("dev.enzim.Files.desktop"),
                "[Desktop Entry]\nType=Application\nName=Files\nComment=Folders and documents\nExec=flatpak run dev.enzim.Files\nX-Flatpak=dev.enzim.Files\n",
            )
            .unwrap();
            fs::write(
                native.join("dev.enzim.Files.desktop"),
                format!(
                    "[Desktop Entry]\nType=Application\nName=Files\nComment=Folders and documents\nExec={}\n",
                    bin.join("enzim-files").display()
                ),
            )
            .unwrap();
            let twin = "org.example.Shared.desktop";
            for (path, fields) in [(&native, ""), (&flatpak, "X-Flatpak=org.example.Shared\n")] {
                fs::write(
                    path.join(twin),
                    format!(
                        "[Desktop Entry]\nType=Application\nName=Shared\nExec=example\n{fields}"
                    ),
                )
                .unwrap();
            }
            for order in [[&flatpak, &native], [&native, &flatpak]] {
                let items = scan(root.path(), &[order[0].clone(), order[1].clone()]);
                assert!(
                    items
                        .iter()
                        .any(|item| item.id == format!("app:desktop/{twin}"))
                );
                let flatpak_twin = items
                    .iter()
                    .find(|item| item.id == format!("app:flatpak/{twin}"))
                    .unwrap();
                assert!(flatpak_twin.legacy_dock_pin.is_none());
                let files: Vec<_> = items
                    .iter()
                    .filter(|item| item.title.starts_with("Files"))
                    .collect();
                assert_eq!(files.len(), 2, "{order:?}");
                assert!(
                    files
                        .iter()
                        .any(|item| item.id == "app:enzim-files" && item.title == "Files")
                );
                // App rows show no second line, so the name carries the label.
                assert!(
                    files.iter().any(|item| item.id.starts_with("app:flatpak/")
                        && item.title == "Files (Flatpak)"
                        && item.subtitle == tr("shell-flatpak-version")),
                    "{order:?}"
                );
            }
        }
        {
            let root = tempfile::tempdir().unwrap();
            let apps = root.path().join("apps");
            fs::create_dir_all(&apps).unwrap();
            fs::write(
                apps.join("dev.enzim.Text.desktop"),
                "[Desktop Entry]\nType=Application\nName=Text\nComment=Edit plain text\nExec=/usr/bin/true\n",
            )
            .unwrap();
            let items = scan(root.path(), &[apps]);
            let text: Vec<_> = items.iter().filter(|item| item.title == "Text").collect();
            assert_eq!(text.len(), 1);
            assert_ne!(text[0].subtitle, tr("shell-not-installed-in-this-desktop"));
            assert!(items.iter().any(|item| item.id == "app:enzim-files"
                && item.subtitle == tr("shell-not-installed-in-this-desktop")));
        }
        {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("file");
            fs::write(&path, "one").unwrap();
            let identity = FileIdentity::capture(&path).unwrap();
            fs::write(&path, "changed content").unwrap();
            assert!(identity.verify(&path).is_err());
            assert_eq!(display_text("safe\u{202e}\nname", 100), "safename");
        }
    }

}


#[cfg(test)]
mod single_main_window_tests {
    use super::*;

    #[test]
    fn single_main_window_detects_desktop_entry_flag() {
        let dir = std::env::temp_dir().join(format!("enzim-smw-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let single = dir.join("dev.enzim.Text.desktop");
        fs::write(
            &single,
            "[Desktop Entry]\nType=Application\nName=Text\nSingleMainWindow=true\nExec=/bin/true\n",
        )
        .unwrap();
        let multi = dir.join("dev.enzim.Files.desktop");
        fs::write(
            &multi,
            "[Desktop Entry]\nType=Application\nName=Files\nSingleMainWindow=false\nExec=/bin/true\n",
        )
        .unwrap();
        let default_app = dir.join("dev.enzim.Plain.desktop");
        fs::write(
            &default_app,
            "[Desktop Entry]\nType=Application\nName=Plain\nExec=/bin/true\n",
        )
        .unwrap();

        assert!(single_main_window(&single));
        assert!(!single_main_window(&multi));
        assert!(!single_main_window(&default_app));

        let _ = fs::remove_dir_all(&dir);
    }
}
