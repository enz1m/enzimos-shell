//! Web app launcher identification, notification attribution, and removal helpers.

use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

pub const BROWSER_APP_ID: &str = "dev.enzim.Browser";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebAppInfo {
    pub launcher_id: String,
    pub web_app_id: String,
    pub owner: String,
    pub site: Option<String>,
    pub data_site: Option<String>,
    pub name: String,
    pub icon: Option<PathBuf>,
    pub desktop_path: PathBuf,
    pub badge: Option<PathBuf>,
    identity: crate::search::catalogue::FileIdentity,
    contents: std::sync::Arc<str>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AppKind {
    #[default]
    Native,
    Flatpak {
        app_id: String,
    },
    WebApp(Box<WebAppInfo>),
}

impl AppKind {
    pub fn is_web_app(&self) -> bool {
        matches!(self, Self::WebApp(_))
    }

    pub fn web_app(&self) -> Option<&WebAppInfo> {
        match self {
            Self::WebApp(info) => Some(info),
            _ => None,
        }
    }

    pub fn flatpak_app_id(&self) -> Option<&str> {
        match self {
            Self::Flatpak { app_id } => Some(app_id.as_str()),
            _ => None,
        }
    }

    pub fn is_removable(&self) -> bool {
        matches!(self, Self::Flatpak { .. } | Self::WebApp(_))
    }
}

/// Validates Flatpak's application-ID grammar (at least three dot-separated components).
pub fn validate_flatpak_app_id(app_id: &str) -> bool {
    fn component_is_valid(component: &str, last: bool) -> bool {
        let allowed =
            |byte: u8| byte.is_ascii_alphabetic() || byte == b'_' || (last && byte == b'-');
        let mut bytes = component.bytes();
        bytes.next().is_some_and(allowed)
            && bytes.all(|byte| allowed(byte) || byte.is_ascii_digit())
    }
    if app_id.len() > 255 {
        return false;
    }
    let components: Vec<&str> = app_id.split('.').collect();
    let Some((last, leading)) = components.split_last() else {
        return false;
    };
    leading.len() >= 2
        && leading
            .iter()
            .all(|component| component_is_valid(component, false))
        && component_is_valid(last, true)
}

/// Validates a web app `<id>`: `w` followed by 16 lowercase hexadecimal digits.
pub fn is_valid_web_app_id(id: &str) -> bool {
    let Some(hex) = id.strip_prefix('w') else {
        return false;
    };
    hex.len() == 16
        && hex
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn portal_applications_dir() -> Option<PathBuf> {
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".local/share"))
        })?;
    Some(data_home.join("xdg-desktop-portal/applications"))
}

fn exported_by_flatpak(path: &Path, id: &str) -> bool {
    let user = std::env::var_os("FLATPAK_USER_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            portal_applications_dir()?
                .parent()?
                .parent()
                .map(|p| p.join("flatpak"))
        });
    let system = std::env::var_os("FLATPAK_SYSTEM_DIR")
        .map_or_else(|| "/var/lib/flatpak".into(), PathBuf::from);
    let Some(file) = path.file_name() else {
        return false;
    };
    let Ok(real) = path.canonicalize() else {
        return false;
    };
    user.into_iter().chain([system]).any(|root| {
        root.is_absolute()
            && path == root.join("exports/share/applications").join(file)
            && root
                .join("app")
                .join(id)
                .join("current/active/export/share/applications")
                .join(file)
                .canonicalize()
                .is_ok_and(|export| export == real)
            && root
                .join("app")
                .join(id)
                .canonicalize()
                .is_ok_and(|app| real.starts_with(app))
    })
}

/// Classifies a desktop entry as a web app, Flatpak app, or native app.
///
/// Web app markers are checked before `X-Flatpak` because DynamicLauncher sets
/// `X-Flatpak` to the owning Browser ID; falling through to Flatpak would target Browser.
pub fn classify_desktop_entry(
    path: &Path,
    desktop_file_name: &str,
    text: &str,
    fields: &BTreeMap<&str, &str>,
    name: &str,
    icon: Option<PathBuf>,
    portal_apps_dir: Option<&Path>,
) -> AppKind {
    let has_web_marker = fields.contains_key("X-Enzim-WebApp")
        || fields.contains_key("X-Enzim-WebApp-Owner")
        || desktop_file_name.contains(".WebApp.");

    if let (Some(owner), Some(web_app_id)) = (
        fields.get("X-Enzim-WebApp-Owner").copied(),
        fields.get("X-Enzim-WebApp").copied(),
    ) {
        let owner_matches = owner == BROWSER_APP_ID && launcher_command(text, web_app_id).is_some();
        let expected_name = format!("{owner}.WebApp.{web_app_id}.desktop");
        let in_portal_dir = portal_apps_dir
            .and_then(|dir| fs::canonicalize(dir).ok())
            .zip(fs::canonicalize(path).ok())
            .is_some_and(|(portal_dir, resolved)| resolved == portal_dir.join(&expected_name));

        if owner_matches
            && is_valid_web_app_id(web_app_id)
            && desktop_file_name == expected_name
            && in_portal_dir
            && let Ok(identity) = crate::search::catalogue::FileIdentity::capture(path)
        {
            let launcher_id = format!("{owner}.WebApp.{web_app_id}");
            return AppKind::WebApp(Box::new(WebAppInfo {
                launcher_id,
                web_app_id: web_app_id.to_owned(),
                owner: owner.to_owned(),
                site: fields
                    .get("X-Enzim-WebApp-Site")
                    .map(|s| (*s).trim().to_owned())
                    .filter(|s| !s.is_empty()),
                data_site: fields
                    .get("X-Enzim-WebApp-Data-Site")
                    .map(|s| (*s).trim().to_owned())
                    .filter(|s| !s.is_empty()),
                name: name.to_owned(),
                icon,
                desktop_path: path.to_owned(),
                identity,
                contents: text.into(),
                badge: None,
            }));
        }
    }

    // A malformed or spoofed web app entry must never fall through to `X-Flatpak`.
    if has_web_marker {
        return AppKind::Native;
    }

    if let Some(flatpak_id) = fields.get("X-Flatpak").copied()
        && validate_flatpak_app_id(flatpak_id)
        && desktop_file_name == format!("{flatpak_id}.desktop")
        && exported_by_flatpak(path, flatpak_id)
    {
        return AppKind::Flatpak {
            app_id: flatpak_id.to_owned(),
        };
    }

    AppKind::Native
}

/// Resolves a portal notification ID `<launcher_id>:<rest>` to a verified web app of `owner`.
pub fn lookup_notification_web_app(owner: &str, notification_id: &str) -> Option<WebAppInfo> {
    let portal_dir = portal_applications_dir()?;
    lookup_notification_web_app_in(owner, notification_id, &portal_dir)
}

pub fn lookup_notification_web_app_in(
    owner: &str,
    notification_id: &str,
    portal_apps_dir: &Path,
) -> Option<WebAppInfo> {
    if !validate_flatpak_app_id(owner) {
        return None;
    }
    let (launcher_id, _) = notification_id.split_once(':')?;
    if !launcher_id.starts_with(&format!("{owner}.WebApp.")) || launcher_id.contains('/') {
        return None;
    }
    let file_name = format!("{launcher_id}.desktop");
    let path = portal_apps_dir.join(&file_name);
    let mut bytes = Vec::new();
    fs::File::open(&path)
        .ok()?
        .take(65537)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 65536 {
        return None;
    }
    let text = std::str::from_utf8(&bytes).ok()?;
    let fields = parse_desktop_entry_fields(text);
    let name = fields.get("Name").copied().unwrap_or_default().trim();
    if name.is_empty() {
        return None;
    }
    let icon = fields
        .get("Icon")
        .copied()
        .and_then(|value| crate::icon_theme::lookup(value, 48));
    match classify_desktop_entry(
        &path,
        &file_name,
        text,
        &fields,
        name,
        icon,
        Some(portal_apps_dir),
    ) {
        AppKind::WebApp(info) if info.owner == owner && info.launcher_id == launcher_id => {
            Some(*info)
        }
        _ => None,
    }
}

pub fn browser_web_apps_notice(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("Its 1 web app stops working too.".into()),
        n => Some(format!("Its {n} web apps stop working too.")),
    }
}

pub fn count_web_apps_for_owner(items: &[crate::search::Item], owner: &str) -> usize {
    items
        .iter()
        .filter(|item| {
            item.app_kind
                .web_app()
                .is_some_and(|info| info.owner == owner)
        })
        .count()
}

pub fn parse_exec_for_removal(info: &WebAppInfo, remove_arg: &str) -> Result<Vec<String>, String> {
    let changed = "This app has changed. Try again.";
    let file = fs::File::open(&info.desktop_path).map_err(|_| changed)?;
    let meta = file.metadata().map_err(|_| changed)?;
    let mut bytes = Vec::new();
    file.take(65537)
        .read_to_end(&mut bytes)
        .map_err(|_| changed)?;
    if crate::search::catalogue::FileIdentity::from_metadata(&meta) != info.identity
        || bytes != info.contents.as_bytes()
    {
        return Err(changed.into());
    }
    let mut words = launcher_command(&info.contents, &info.web_app_id).ok_or(changed)?;
    words.push(remove_arg.to_owned());
    Ok(words)
}

fn launcher_command(text: &str, id: &str) -> Option<Vec<String>> {
    let fields = parse_desktop_entry_fields(text);
    let mut words = split_exec_words(&unescape_desktop_value(fields.get("Exec")?))?;
    let web = format!("--web-app={id}");
    match fields.get("X-Flatpak").copied() {
        Some(BROWSER_APP_ID)
            if words
                == [
                    "flatpak",
                    "run",
                    "--command=enzim-browser",
                    BROWSER_APP_ID,
                    &web,
                ] =>
        {
            words[0] = "/usr/bin/flatpak".into();
        }
        None if cfg!(debug_assertions) && words == ["enzim-browser", &web] => (),
        _ => return None,
    }
    Some(words)
}

fn parse_desktop_entry_fields(text: &str) -> BTreeMap<&str, &str> {
    let mut in_section = false;
    let mut fields = BTreeMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_section = trimmed == "[Desktop Entry]";
            continue;
        }
        if in_section
            && let Some((key, value)) = trimmed.split_once('=')
            && fields.insert(key.trim(), value.trim()).is_some()
        {
            return BTreeMap::new();
        }
    }
    fields
}

fn unescape_desktop_value(value: &str) -> String {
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

fn split_exec_words(exec: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut chars = exec.trim().chars().peekable();
    while chars.peek().is_some() {
        let mut word = String::new();
        let mut quote: Option<char> = None;
        while let Some(c) = chars.next() {
            match (quote, c) {
                (None, '"' | '\'') => quote = Some(c),
                (Some(q), c) if c == q => quote = None,
                (Some('"'), '\\') => word.push(chars.next()?),
                (None, c) if c.is_whitespace() => break,
                (_, c) => word.push(c),
            }
        }
        if quote.is_some() {
            return None;
        }
        words.push(word);
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
    }
    Some(words)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn web_app_is_classified_before_x_flatpak_and_never_targets_browser() {
        let temp = tempfile::tempdir().unwrap();
        let portal_dir = temp.path().join("xdg-desktop-portal/applications");
        let apps_dir = temp.path().join("applications");
        fs::create_dir_all(&portal_dir).unwrap();
        fs::create_dir_all(&apps_dir).unwrap();

        let id = "dev.enzim.Browser.WebApp.w0123456789abcdef.desktop";
        let real_path = portal_dir.join(id);
        let link_path = apps_dir.join(id);
        fs::write(
            &real_path,
            "[Desktop Entry]\nType=Application\nName=Teams\n\
             Exec=flatpak run --command=enzim-browser 'dev.enzim.Browser' --web-app=w0123456789abcdef\n\
             X-Flatpak=dev.enzim.Browser\n\
             X-Enzim-WebApp=w0123456789abcdef\n\
             X-Enzim-WebApp-Owner=dev.enzim.Browser\n\
             X-Enzim-WebApp-Site=teams.example.com\n\
             X-Enzim-WebApp-Data-Site=example.com\n",
        )
        .unwrap();
        symlink(&real_path, &link_path).unwrap();

        let text = fs::read_to_string(&link_path).unwrap();
        for extra in [
            "Exec=enzim-browser",
            "Name=Other",
            "X-Flatpak=dev.enzim.Browser",
        ] {
            assert!(launcher_command(&format!("{text}{extra}"), "w0123456789abcdef").is_none());
        }
        let fields = parse_desktop_entry_fields(&text);
        let kind = classify_desktop_entry(
            &link_path,
            id,
            &text,
            &fields,
            "Teams",
            None,
            Some(&portal_dir),
        );
        assert!(
            matches!(kind, AppKind::WebApp(ref info) if info.owner == "dev.enzim.Browser" && info.web_app_id == "w0123456789abcdef")
        );
        assert_eq!(kind.flatpak_app_id(), None);

        let args = parse_exec_for_removal(kind.web_app().unwrap(), "--remove=keep").unwrap();
        assert_eq!(
            args,
            vec![
                "/usr/bin/flatpak",
                "run",
                "--command=enzim-browser",
                "dev.enzim.Browser",
                "--web-app=w0123456789abcdef",
                "--remove=keep",
            ]
        );

        fs::write(
            &real_path,
            text.replace("0123456789abcdef", "fedcba9876543210"),
        )
        .unwrap();
        assert!(parse_exec_for_removal(kind.web_app().unwrap(), "--remove=delete").is_err());

        // A desktop file outside the portal directory with X-Enzim-WebApp must NOT become Flatpak Browser.
        let spoof_path = apps_dir.join("dev.enzim.Browser.WebApp.wfedcba9876543210.desktop");
        fs::write(&spoof_path, &text).unwrap();
        let spoof_kind = classify_desktop_entry(
            &spoof_path,
            "dev.enzim.Browser.WebApp.wfedcba9876543210.desktop",
            &text,
            &fields,
            "Spoof",
            None,
            Some(&portal_dir),
        );
        assert_eq!(spoof_kind, AppKind::Native);
    }

    #[test]
    fn notification_lookup_matches_only_verified_owner_web_apps() {
        let temp = tempfile::tempdir().unwrap();
        let portal_dir = temp.path().join("xdg-desktop-portal/applications");
        fs::create_dir_all(&portal_dir).unwrap();

        let launcher_id = "dev.enzim.Browser.WebApp.w0123456789abcdef";
        let file = portal_dir.join(format!("{launcher_id}.desktop"));
        fs::write(
            &file,
            "[Desktop Entry]\nType=Application\nName=Teams\n\
             Exec=flatpak run --command=enzim-browser dev.enzim.Browser --web-app=w0123456789abcdef\n\
             X-Flatpak=dev.enzim.Browser\n\
             X-Enzim-WebApp=w0123456789abcdef\n\
             X-Enzim-WebApp-Owner=dev.enzim.Browser\n",
        )
        .unwrap();

        let found = lookup_notification_web_app_in(
            "dev.enzim.Browser",
            &format!("{launcher_id}:msg-1"),
            &portal_dir,
        );
        assert_eq!(found.as_ref().map(|w| w.name.as_str()), Some("Teams"));
        assert!(
            lookup_notification_web_app_in(
                "org.example.Other",
                &format!("{launcher_id}:msg-1"),
                &portal_dir,
            )
            .is_none()
        );
        assert!(
            lookup_notification_web_app_in("dev.enzim.Browser", "plain-id", &portal_dir).is_none()
        );
    }
}
