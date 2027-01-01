//! Who can sign in and into which session, for the greeter.

use enzimos_shell::i18n;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct User {
    pub name: String,
    pub display: String,
    pub uid: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Session {
    /// The `.desktop` file's stem, stable across renames of `Name`.
    pub id: String,
    pub name: String,
    pub exec: String,
    pub desktop_names: String,
    pub icon: Option<String>,
    /// The entry file, for the `%k` field code.
    pub path: PathBuf,
}

fn uid_range(login_defs: &str) -> (u32, u32) {
    let value = |key: &str| {
        login_defs.lines().find_map(|line| {
            let mut words = line.split_whitespace();
            (words.next() == Some(key))
                .then(|| words.next()?.parse().ok())
                .flatten()
        })
    };
    (
        value("UID_MIN").unwrap_or(1000),
        value("UID_MAX").unwrap_or(60000),
    )
}

pub(crate) fn parse_users(passwd: &str, login_defs: &str) -> Vec<User> {
    let (min, max) = uid_range(login_defs);
    let mut users: Vec<(u32, User)> = passwd
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split(':').collect();
            let [name, _, uid, _, gecos, _, shell] = fields.as_slice() else {
                return None;
            };
            let uid: u32 = uid.parse().ok()?;
            let shell = shell.trim();
            let usable = (min..=max).contains(&uid)
                && !name.is_empty()
                && !shell.is_empty()
                && !["nologin", "false"].iter().any(|s| shell.ends_with(s));
            let real = gecos.split(',').next().unwrap_or("").trim();
            usable.then(|| {
                (
                    uid,
                    User {
                        name: (*name).to_owned(),
                        uid,
                        display: if real.is_empty() {
                            (*name).to_owned()
                        } else {
                            real.to_owned()
                        },
                    },
                )
            })
        })
        .collect();
    users.sort_by_key(|(uid, _)| *uid);
    users.into_iter().map(|(_, user)| user).take(64).collect()
}

pub(crate) fn users() -> Vec<User> {
    let users = parse_users(
        &std::fs::read_to_string("/etc/passwd").unwrap_or_default(),
        &std::fs::read_to_string("/etc/login.defs").unwrap_or_default(),
    );
    sign_in_users(users)
}

/// Keep the local list if AccountsService is unavailable. PAM still checks each login.
fn sign_in_users(mut users: Vec<User>) -> Vec<User> {
    const SERVICE: &str = "org.freedesktop.Accounts";
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return users;
    };
    let mut hidden = Vec::new();
    let read = async {
        let connection = zbus::Connection::system().await.ok()?;
        let accounts = zbus::Proxy::new(&connection, SERVICE, "/org/freedesktop/Accounts", SERVICE)
            .await
            .ok()?;
        for user in &users {
            let Ok(path) = accounts
                .call::<_, _, zbus::zvariant::OwnedObjectPath>(
                    "FindUserById",
                    &(i64::from(user.uid),),
                )
                .await
            else {
                continue;
            };
            let Ok(account) =
                zbus::Proxy::new(&connection, SERVICE, path, "org.freedesktop.Accounts.User").await
            else {
                continue;
            };
            if account
                .get_property::<bool>("Locked")
                .await
                .unwrap_or(false)
                || account
                    .get_property::<bool>("SystemAccount")
                    .await
                    .unwrap_or(false)
            {
                hidden.push(user.uid);
            }
        }
        Some(())
    };
    runtime.block_on(async {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), read).await;
    });
    users.retain(|user| !hidden.contains(&user.uid));
    users
}

pub(crate) fn preferences(name: &str) -> (i18n::Language, Option<String>, Option<u32>) {
    use enzimos_shell::settings::{LOGIN_DISPLAY_INTERFACE, valid_primary_display};
    use zbus::zvariant::OwnedObjectPath;
    const SERVICE: &str = "org.freedesktop.Accounts";
    let read = async {
        let connection = zbus::Connection::system().await.ok()?;
        let accounts = zbus::Proxy::new(&connection, SERVICE, "/org/freedesktop/Accounts", SERVICE)
            .await
            .ok()?;
        let path: OwnedObjectPath = accounts.call("FindUserByName", &(name,)).await.ok()?;
        let user = zbus::Proxy::new(
            &connection,
            SERVICE,
            path.clone(),
            "org.freedesktop.Accounts.User",
        )
        .await
        .ok()?;
        let saved: String = user.get_property("Language").await.unwrap_or_default();
        let language = enzui_core::localization::Locale::from_posix(&saved)
            .ok()
            .and_then(|locale| {
                let locale = locale.to_string();
                i18n::Language::from_key(&locale)
                    .or_else(|| i18n::Language::from_key(locale.split_once('-')?.0))
            })
            .unwrap_or_default();
        let (display, corners) = if let Ok(profile) =
            zbus::Proxy::new(&connection, SERVICE, path, LOGIN_DISPLAY_INTERFACE).await
        {
            let display = profile
                .get_property::<String>("PrimaryDisplay")
                .await
                .ok()
                .filter(|name| valid_primary_display(name));
            let corners = profile
                .get_property::<u32>("ScreenCorners")
                .await
                .ok()
                .filter(|v| *v <= 3);
            (display, corners)
        } else {
            (None, None)
        };
        Some((language, display, corners))
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()
        .and_then(|runtime| {
            runtime.block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(2), read)
                    .await
                    .ok()
                    .flatten()
            })
        })
        .unwrap_or_default()
}

pub(crate) fn parse_session(id: &str, text: &str) -> Option<Session> {
    let mut in_entry = false;
    let (mut name, mut exec, mut names, mut hidden, mut icon) =
        (None, None, String::new(), false, None);
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "Name" => name = Some(value.trim().to_owned()),
            "Exec" => exec = Some(value.trim().to_owned()),
            "Icon" => icon = Some(value.trim().to_owned()).filter(|i| !i.is_empty()),
            "DesktopNames" => names = value.trim().trim_end_matches(';').replace(';', ":"),
            "Hidden" | "NoDisplay" => hidden |= value.trim() == "true",
            _ => {}
        }
    }
    let locale = i18n::current().locale().to_string().replace('-', "_");
    let language = locale.split('_').next().unwrap_or("en");
    let mut localized = std::collections::BTreeMap::new();
    let mut active = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            active = line == "[Desktop Entry]";
            continue;
        }
        if active && let Some((key, value)) = line.split_once('=') {
            localized.entry(key.trim()).or_insert_with(|| value.trim());
        }
    }
    if let Some(value) = localized
        .get(format!("Name[{locale}]").as_str())
        .or_else(|| localized.get(format!("Name[{language}]").as_str()))
    {
        name = Some((*value).to_owned());
    }
    let exec = exec.filter(|e| !e.is_empty())?;
    (!hidden).then(|| Session {
        id: id.to_owned(),
        name: name.unwrap_or_else(|| id.to_owned()),
        exec,
        desktop_names: names,
        icon,
        path: PathBuf::new(),
    })
}

impl Session {
    pub(crate) fn command(&self) -> Result<Vec<String>, String> {
        let path = self.path.to_string_lossy();
        let entry = crate::exec::Entry {
            name: &self.name,
            icon: self.icon.as_deref(),
            path: &path,
        };
        crate::exec::argv(&self.exec, &entry).map(|args| crate::exec::greetd_command(&args))
    }
}

fn session_dirs() -> Vec<PathBuf> {
    let dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs.split(':')
        .filter(|d| d.starts_with('/'))
        .map(|d| Path::new(d).join("wayland-sessions"))
        .collect()
}

// Wayland sessions, enzimOS first; an earlier data directory wins.
pub(crate) fn sessions() -> Vec<Session> {
    let mut sessions: Vec<Session> = Vec::new();
    for dir in session_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "desktop"))
            .collect();
        paths.sort();
        for path in paths {
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if sessions.iter().any(|s| s.id == id) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if let Some(mut session) = parse_session(id, &text) {
                session.path.clone_from(&path);
                sessions.push(session);
            }
        }
    }
    sessions.sort_by_key(|s| s.id != "enzimos");
    sessions.truncate(32);
    sessions
}

// The greeter's HOME can be temporary, so only the tmpfiles-managed directory outlives a restart.
fn state_file() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|c| c.is_absolute())
        .unwrap_or_else(|| PathBuf::from("/var/cache"))
        .join("enzimos-greeter/last")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Choice<'a> {
    user: &'a str,
    session: &'a str,
    /// `None` in files written before choices recorded it.
    uid: Option<u32>,
}

impl Choice<'_> {
    fn belongs_to(&self, account: &User) -> bool {
        self.user == account.name && self.uid.is_none_or(|uid| uid == account.uid)
    }
}

/// The state file holds the last user, their session, then a `user<TAB>session<TAB>uid` line for
/// each account that has signed in.
fn choices(text: &str) -> Vec<Choice<'_>> {
    let mut choices: Vec<Choice> = Vec::new();
    for line in text.lines().skip(2) {
        let mut fields = line.split('\t');
        if let (Some(user), Some(session)) = (fields.next(), fields.next())
            && choices.iter().all(|known| known.user != user)
        {
            let uid = fields.next().and_then(|uid| uid.parse().ok());
            choices.push(Choice { user, session, uid });
        }
    }
    let mut last = text.lines();
    if let (Some(user), Some(session)) = (last.next(), last.next())
        && choices.iter().all(|known| known.user != user)
    {
        choices.push(Choice {
            user,
            session,
            uid: None,
        });
    }
    choices
}

fn remembered(text: &str, account: &User, session: &str) -> String {
    let User { name, uid, .. } = account;
    let others = choices(text)
        .into_iter()
        .filter(|choice| choice.user != name)
        .take(63)
        .map(|choice| {
            let uid = choice.uid.map(|uid| format!("\t{uid}")).unwrap_or_default();
            format!("{}\t{}{uid}\n", choice.user, choice.session)
        });
    std::iter::once(format!("{name}\n{session}\n{name}\t{session}\t{uid}\n"))
        .chain(others)
        .collect()
}

pub(crate) fn last_user() -> Option<String> {
    let text = std::fs::read_to_string(state_file()).unwrap_or_default();
    text.lines()
        .next()
        .filter(|user| !user.is_empty())
        .map(str::to_owned)
}

/// The session this account used last, or the first one: another account's choice never applies.
pub(crate) fn session_for(account: &User, sessions: &[Session]) -> usize {
    let text = std::fs::read_to_string(state_file()).unwrap_or_default();
    choices(&text)
        .into_iter()
        .find(|choice| choice.belongs_to(account))
        .and_then(|choice| sessions.iter().position(|s| s.id == choice.session))
        .unwrap_or(0)
}

pub(crate) fn remember(account: &User, session: &str) {
    if let Err(error) = remember_in(&state_file(), account, session) {
        eprintln!("Cannot remember the session choice: {error}");
    }
}

/// Replaces the file in one step, so a full disk or an unreadable file costs nobody their choice.
fn remember_in(path: &Path, account: &User, session: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = match std::fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    let next = path.with_extension("new");
    let written = std::fs::File::create(&next)
        .and_then(|mut file| {
            file.write_all(remembered(&text, account, session).as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&next, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&next);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(name: &str, uid: u32) -> User {
        User {
            name: name.into(),
            display: name.into(),
            uid,
        }
    }

    #[test]
    fn a_session_choice_stays_with_the_account_that_made_it() {
        let (one, two) = (user("one", 1000), user("two", 1001));
        let choice = |text: &str, account: &User| {
            choices(text)
                .into_iter()
                .find(|choice| choice.belongs_to(account))
                .map(|choice| choice.session.to_owned())
        };
        let text = remembered("one\nplasma\n", &two, "enzimos");
        assert!(text.starts_with("two\nenzimos\n"));
        assert_eq!(choice(&text, &one).as_deref(), Some("plasma"));
        let text = remembered(&text, &one, "sway");
        assert_eq!(choice(&text, &one).as_deref(), Some("sway"));
        assert_eq!(choice(&text, &two).as_deref(), Some("enzimos"));
        assert_eq!(choice(&text, &user("one", 1002)), None);
    }

    #[test]
    fn a_failed_write_keeps_the_saved_choices() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("last");
        remember_in(&path, &user("one", 1000), "sway").unwrap();
        let saved = std::fs::read(&path).unwrap();
        std::fs::create_dir(path.with_extension("new")).unwrap();
        assert!(remember_in(&path, &user("two", 1001), "enzimos").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), saved);
    }

    // The fixture marks uid 1001 locked and uid 1002 as a system account.
    #[test]
    #[ignore = "needs an AccountsService fixture on DBUS_SYSTEM_BUS_ADDRESS"]
    fn accounts_service_lock_state_is_read() {
        let users = vec![
            user("regular", 1000),
            user("locked", 1001),
            user("system", 1002),
        ];
        assert_eq!(sign_in_users(users), [user("regular", 1000)]);
    }
}
