//! New access that app updates brought: told once, marked once in Settings.
//!
//! Keeps, for each person, what every installed app declared when they last
//! heard of it, and compares that with what is installed now. So it does not
//! matter who or what updated an app.

use crate::sandbox_policy::{self, Category};
use crate::web_apps::validate_flatpak_app_id as valid;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub type Access = Vec<(Category, String)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub app: String,
    pub access: Access,
}

/// Installed refs and what each declares.
pub type Declared = Vec<(String, String)>;

/// What Settings has not shown yet for one app.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unseen {
    /// The app list already marked it once.
    pub listed: bool,
    pub access: Access,
    /// What `access` was read from, to remember once it was shown.
    pub declared: Declared,
}

/// What the person last heard of one installed ref.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Known {
    /// Told by a notice, or nothing to tell.
    told: String,
    /// Shown in the app's permissions.
    reviewed: String,
    /// Marked in the app list.
    listed: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Memory {
    /// When the last notice came, in milliseconds.
    #[serde(default)]
    announced: u64,
    #[serde(default)]
    apps: BTreeMap<String, Known>,
}

/// What to do about new access now.
#[derive(Debug, PartialEq, Eq)]
pub enum Check {
    Nothing,
    Later(Duration),
    Tell(Vec<Update>),
}

const QUIET: Duration = Duration::from_mins(1);
const BETWEEN_NOTICES: Duration = Duration::from_hours(24);
const MAX_METADATA: u64 = 256 * 1024;
const MAX_MEMORY: u64 = 16 * 1024 * 1024;

fn home(key: &str, fallback: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(fallback)))
}

fn memory_path() -> Option<PathBuf> {
    home("XDG_STATE_HOME", ".local/state").map(|p| p.join("enzimos/app-access.json"))
}

/// The person's own installation first, then the one for everyone.
#[must_use]
pub fn installations() -> Vec<(&'static str, PathBuf)> {
    let user = std::env::var_os("FLATPAK_USER_DIR")
        .map(PathBuf::from)
        .or_else(|| home("XDG_DATA_HOME", ".local/share").map(|p| p.join("flatpak")));
    let system = std::env::var_os("FLATPAK_SYSTEM_DIR")
        .map_or_else(|| PathBuf::from("/var/lib/flatpak"), PathBuf::from);
    user.map(|user| ("user", user))
        .into_iter()
        .chain([("system", system)])
        .collect()
}

fn read(path: &Path, most: u64) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    (meta.is_file() && meta.len() <= most).then(|| fs::read_to_string(path).ok())?
}

/// The groups of an app's metadata that say what it may reach.
fn declared(metadata: &str) -> String {
    let mut inside = false;
    let mut kept = String::new();
    for line in metadata.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = ["[Context]", "[Session Bus Policy]", "[System Bus Policy]"].contains(&line);
        }
        if inside && !line.is_empty() && !line.starts_with('#') {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    kept
}

fn folders(path: &Path) -> std::io::Result<Vec<(String, PathBuf)>> {
    let entries = match fs::read_dir(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir()
            && let Ok(name) = entry.file_name().into_string()
        {
            found.push((name, entry.path()));
        }
    }
    Ok(found)
}

/// Every installed ref with what it declares; `None` where that cannot be read now.
fn installed(
    installations: &[(&str, PathBuf)],
) -> std::io::Result<BTreeMap<String, Option<String>>> {
    let mut found = BTreeMap::new();
    for (scope, root) in installations {
        for (app, path) in folders(&root.join("app"))? {
            if !valid(&app) {
                continue;
            }
            for (arch, path) in folders(&path)? {
                for (branch, path) in folders(&path)? {
                    found.insert(
                        format!("{scope}/{app}/{arch}/{branch}"),
                        read(&path.join("active/metadata"), MAX_METADATA)
                            .map(|metadata| declared(&metadata)),
                    );
                }
            }
        }
    }
    Ok(found)
}

/// Reads and changes the memory while no other part of the desktop does.
fn change<T>(path: &Path, edit: impl FnOnce(&mut Memory) -> T) -> std::io::Result<T> {
    let folder = path.parent().unwrap_or(path);
    fs::create_dir_all(folder)?;
    let lock = fs::File::create(path.with_extension("lock"))?;
    lock.lock()?;
    let before: Memory = read(path, MAX_MEMORY)
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let mut memory = before.clone();
    let result = edit(&mut memory);
    if memory != before {
        let temporary = path.with_extension("new");
        fs::write(&temporary, serde_json::to_string(&memory)?)?;
        fs::rename(&temporary, path)?;
    }
    Ok(result)
}

/// Forgets apps that are gone. One seen for the first time has nothing new.
fn follow(memory: &mut Memory, installed: &BTreeMap<String, Option<String>>) {
    memory.apps.retain(|key, _| installed.contains_key(key));
    for (key, declared) in installed {
        if let Some(declared) = declared {
            memory.apps.entry(key.clone()).or_insert_with(|| Known {
                told: declared.clone(),
                reviewed: declared.clone(),
                listed: declared.clone(),
            });
        }
    }
}

/// A ref whose declared access is not the one the person knows.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Changed {
    key: String,
    known: String,
    now: String,
    listed: bool,
}

fn changed(
    memory: &Memory,
    installed: &BTreeMap<String, Option<String>>,
    known: impl Fn(&Known) -> &String,
) -> Vec<Changed> {
    installed
        .iter()
        .filter_map(|(key, now)| {
            let (now, app) = (now.as_ref()?, memory.apps.get(key)?);
            let known = known(app);
            (known != now).then(|| Changed {
                key: key.clone(),
                known: known.clone(),
                now: now.clone(),
                listed: app.listed == *now,
            })
        })
        .collect()
}

fn name(value: &str) -> &str {
    let value = value.strip_prefix('!').unwrap_or(value);
    value.split(':').next().unwrap_or(value)
}

/// Whether both name the same access, whatever its mode.
#[must_use]
pub fn same(left: &(Category, String), category: Category, value: &str) -> bool {
    left.0 == category && name(&left.1) == name(value)
}

/// Whether an override file decides about this access, for or against it.
fn decided(policy: &str, category: Category, value: &str) -> bool {
    let (group, key) = match category {
        Category::SessionBus => ("[Session Bus Policy]", value),
        Category::SystemBus => ("[System Bus Policy]", value),
        _ => ("[Context]", category.key()),
    };
    let mut inside = false;
    policy.lines().map(str::trim).any(|line| {
        if line.starts_with('[') {
            inside = line == group;
            return false;
        }
        inside
            && line.split_once('=').is_some_and(|(known, items)| {
                known.trim() == key
                    && (group != "[Context]"
                        || items
                            .split(';')
                            .any(|item| name(item.trim()) == name(value)))
            })
    })
}

fn app(key: &str) -> &str {
    key.split('/').nth(1).unwrap_or(key)
}

/// Leaves out what a choice of the person already allows or blocks.
fn undecided(mut access: Access, key: &str, installations: &[(&str, PathBuf)]) -> Access {
    // Overrides for everyone do not apply to the person's own apps.
    let policies: Vec<String> = installations
        .iter()
        .filter(|(scope, _)| *scope == "user" || key.starts_with("system/"))
        .flat_map(|(_, root)| ["global", app(key)].map(|file| root.join("overrides").join(file)))
        .filter_map(|path| read(&path, MAX_METADATA))
        .collect();
    access.retain(|(category, value)| {
        !policies
            .iter()
            .any(|policy| decided(policy, *category, value))
    });
    access
}

/// The new access of each changed ref, by the permission service's own rule.
async fn compare(changed: &[Changed]) -> Result<Vec<Access>, String> {
    let pairs: Vec<(&str, &str)> = changed
        .iter()
        .map(|changed| (changed.known.as_str(), changed.now.as_str()))
        .collect();
    let found = sandbox_policy::new_access(&pairs).await?;
    let installations = installations();
    Ok(found
        .into_iter()
        .zip(changed)
        .map(|(access, changed)| undecided(access, &changed.key, &installations))
        .collect())
}

/// Whether some program is changing apps at the moment.
fn updating() -> bool {
    let Ok(processes) = fs::read_dir("/proc") else {
        return false;
    };
    processes.filter_map(Result::ok).any(|process| {
        let path = process.path();
        // The kernel keeps the first 15 bytes of a name.
        match fs::read_to_string(path.join("comm"))
            .as_deref()
            .map(str::trim)
        {
            Ok("flatpak-auto-up" | "enzimos-app-per") => true,
            Ok("flatpak") => fs::read(path.join("cmdline")).is_ok_and(|line| {
                line.split(|byte| *byte == 0)
                    .skip(1)
                    .find(|word| !word.starts_with(b"-"))
                    .is_some_and(|word| [&b"update"[..], b"upgrade", b"install"].contains(&word))
            }),
            _ => false,
        }
    })
}

/// How long until `after` has passed since `time`; a time still to come is wrong.
fn left(time: SystemTime, after: Duration) -> Option<Duration> {
    after
        .checked_sub(SystemTime::now().duration_since(time).ok()?)
        .filter(|left| !left.is_zero())
}

/// How long to wait for the current round of updates to be over.
fn round_ends(installations: &[(&str, PathBuf)]) -> Option<Duration> {
    installations
        .iter()
        .filter_map(|(_, root)| fs::metadata(root.join(".changed")).ok()?.modified().ok())
        .filter_map(|time| left(time, QUIET))
        .max()
        .or_else(|| updating().then_some(QUIET))
}

/// Looks for new access the person was not told of. Each comes only once.
pub async fn check() -> Check {
    let Some(path) = memory_path() else {
        return Check::Nothing;
    };
    let memory = path.clone();
    let looked = tokio::task::spawn_blocking(move || -> std::io::Result<_> {
        let installations = installations();
        let installed = installed(&installations)?;
        let changed = change(&memory, |memory| {
            follow(memory, &installed);
            changed(memory, &installed, |app| &app.told)
        })?;
        let wait = (!changed.is_empty())
            .then(|| round_ends(&installations))
            .flatten();
        Ok((changed, wait))
    })
    .await;
    let changed = match looked {
        Ok(Ok((_, Some(wait)))) => return Check::Later(wait),
        Ok(Ok((changed, None))) if !changed.is_empty() => changed,
        Ok(Err(error)) => {
            eprintln!("Installed app permissions could not be read: {error}");
            return Check::Nothing;
        }
        _ => return Check::Nothing,
    };
    let found = match compare(&changed).await {
        Ok(found) => found,
        Err(error) => {
            eprintln!("New app permissions could not be compared: {error}");
            return Check::Nothing;
        }
    };
    tokio::task::spawn_blocking(move || {
        change(&path, |memory| tell(memory, &changed, found)).unwrap_or_else(|error| {
            eprintln!("New app permissions were not announced: {error}");
            Check::Nothing
        })
    })
    .await
    .unwrap_or(Check::Nothing)
}

/// Remembers what is told now, or what never needs to be.
fn tell(memory: &mut Memory, changed: &[Changed], found: Vec<Access>) -> Check {
    let news = found.iter().any(|access| !access.is_empty());
    let announced = UNIX_EPOCH + Duration::from_millis(memory.announced);
    let wait = left(announced, BETWEEN_NOTICES).filter(|_| news);
    let mut updates: Vec<Update> = Vec::new();
    for (changed, access) in changed.iter().zip(found) {
        if wait.is_some() && !access.is_empty() {
            continue;
        }
        let Some(known) = memory.apps.get_mut(&changed.key) else {
            continue;
        };
        known.told.clone_from(&changed.now);
        merge(&mut updates, app(&changed.key), access);
    }
    if let Some(wait) = wait {
        return Check::Later(wait);
    }
    if updates.is_empty() {
        return Check::Nothing;
    }
    memory.announced = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| u64::try_from(time.as_millis()).unwrap_or(0));
    Check::Tell(updates)
}

fn merge(updates: &mut Vec<Update>, app: &str, access: Access) {
    if access.is_empty() {
        return;
    }
    let Some(known) = updates.iter_mut().find(|known| known.app == app) else {
        updates.push(Update {
            app: app.to_owned(),
            access,
        });
        return;
    };
    for access in access {
        if !known.access.contains(&access) {
            known.access.push(access);
        }
    }
}

/// New access per app that its permissions in Settings have not shown yet.
pub async fn unseen() -> BTreeMap<String, Unseen> {
    let looked = tokio::task::spawn_blocking(|| {
        let memory = read(&memory_path()?, MAX_MEMORY)?;
        let memory: Memory = serde_json::from_str(&memory).ok()?;
        let installed = installed(&installations()).ok()?;
        Some(changed(&memory, &installed, |app| &app.reviewed))
    })
    .await;
    let Ok(Some(changed)) = looked else {
        return BTreeMap::new();
    };
    if changed.is_empty() {
        return BTreeMap::new();
    }
    compare(&changed)
        .await
        .map(|found| by_app(changed, found))
        .unwrap_or_default()
}

fn by_app(changed: Vec<Changed>, found: Vec<Access>) -> BTreeMap<String, Unseen> {
    let mut apps: BTreeMap<String, Unseen> = BTreeMap::new();
    for (changed, access) in changed.into_iter().zip(found) {
        if access.is_empty() {
            continue;
        }
        let unseen = apps
            .entry(app(&changed.key).to_owned())
            .or_insert_with(|| Unseen {
                listed: true,
                ..Unseen::default()
            });
        unseen.listed &= changed.listed;
        unseen.access.extend(access);
        unseen.declared.push((changed.key, changed.now));
    }
    apps
}

/// Remembers that Settings showed this: in an app's permissions, or else in
/// the app list.
pub fn mark_seen(declared: Declared, reviewed: bool) {
    let Some(path) = memory_path() else {
        return;
    };
    if let Err(error) = change(&path, |memory| mark(memory, declared, reviewed)) {
        eprintln!("Reviewed app permissions were not remembered: {error}");
    }
}

fn mark(memory: &mut Memory, declared: Declared, reviewed: bool) {
    for (key, declared) in declared {
        if let Some(known) = memory.apps.get_mut(&key) {
            if reviewed {
                known.told.clone_from(&declared);
                known.reviewed = declared;
            } else {
                known.listed = declared;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_access_is_told_and_marked_once_and_never_against_a_choice() {
        let root = tempfile::tempdir().unwrap();
        let (user, system) = (root.path().join("user"), root.path().join("system"));
        let installations = [("user", user.clone()), ("system", system.clone())];
        let deploy = |root: &Path, app: &str, context: &str| {
            let folder = root.join("app").join(app).join("x86_64/stable/active");
            fs::create_dir_all(&folder).unwrap();
            let text = format!("[Application]\nname={app}\n\n[Context]\n{context}\n");
            fs::write(folder.join("metadata"), text).unwrap();
        };
        let file = root.path().join("state/memory.json");
        let look = || {
            let installed = installed(&installations).unwrap();
            change(&file, |memory| {
                follow(memory, &installed);
                changed(memory, &installed, |app| &app.told)
            })
            .unwrap()
        };
        let network = || vec![(Category::Shared, "network".to_owned())];

        deploy(&user, "org.example.One", "shared=ipc;");
        deploy(&system, "org.example.Two", "shared=ipc;");
        assert_eq!(look(), [], "the first look only remembers");
        deploy(&system, "org.example.Two", "shared=ipc;network;");
        deploy(&user, "org.example.New", "shared=network;");
        let found = look();
        assert_eq!(found.len(), 1, "a new app is not an update");
        assert_eq!(found[0].known, "[Context]\nshared=ipc;\n");

        let told = change(&file, |memory| tell(memory, &found, vec![network()])).unwrap();
        assert!(matches!(told, Check::Tell(updates) if updates[0].app == "org.example.Two"));
        assert_eq!(look(), []);

        // The second notice of a day waits, and access that is gone by then is not told.
        deploy(&user, "org.example.One", "shared=network;");
        let found = look();
        let later = change(&file, |memory| tell(memory, &found, vec![network()])).unwrap();
        assert!(matches!(later, Check::Later(_)));
        deploy(&user, "org.example.One", "shared=ipc;");
        assert_eq!(look(), []);

        let marks = || {
            let memory: Memory = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
            let installed = installed(&installations).unwrap();
            let changed = changed(&memory, &installed, |app| &app.reviewed);
            let found = changed.iter().map(|_| network()).collect();
            by_app(changed, found)
        };
        let unseen = marks()["org.example.Two"].clone();
        assert!(!unseen.listed);
        change(&file, |memory| mark(memory, unseen.declared.clone(), false)).unwrap();
        assert!(marks()["org.example.Two"].listed);
        change(&file, |memory| mark(memory, unseen.declared, true)).unwrap();
        assert!(marks().is_empty());

        fs::create_dir_all(user.join("overrides")).unwrap();
        fs::write(
            user.join("overrides/org.example.Two"),
            "[Context]\nshared=!network;\n",
        )
        .unwrap();
        let key = "system/org.example.Two/x86_64/stable";
        assert!(undecided(network(), key, &installations).is_empty());
    }
}
