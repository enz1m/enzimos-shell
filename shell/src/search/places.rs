//! The folders and recent files offered beside the apps.

use super::{Category, Item, Target, catalogue::FileIdentity, preferences::Preferences};
use crate::{chooser_places, i18n::tr};
use enzui_widgets::file_icon::FileIconQuery;
use sha2::{Digest, Sha256};
use std::{
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

pub const MAX_PLACES: usize = 24;
pub const MAX_RECENT: usize = 4;
const ICON: u32 = 48;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Places {
    pub folders: Vec<Item>,
    pub recent: Vec<Item>,
}

fn id(kind: &str, path: &Path) -> String {
    format!("{kind}:{:x}", Sha256::digest(path.as_os_str().as_bytes()))
}

fn folder(label: String, icon: &str, path: PathBuf) -> Item {
    let image = chooser_places::user_folder_icon(&path)
        .and_then(|name| crate::icon_theme::lookup(name, ICON))
        .or_else(|| crate::icon_theme::lookup("folder", ICON));
    Item::new(
        id("place", &path),
        Category::Files,
        label,
        "",
        tr("shell-open"),
        icon,
        Some(Target::Folder(path)),
    )
    .with_image(image)
}

/// The person's folders: the usual ones, those pinned in Files, then those
/// pinned here, without the ones removed here.
fn folders(preferences: &Preferences) -> Vec<Item> {
    // Music and Videos come last, so a narrow panel shows the everyday folders.
    const ORDER: [&str; 7] = [
        "house",
        "download",
        "file-text",
        "image",
        "monitor",
        "music",
        "video",
    ];
    let mut places = chooser_places::user_folders();
    places.sort_by_key(|place| ORDER.iter().position(|icon| *icon == place.icon));
    let pinned = chooser_places::pinned(&places);
    places.extend(pinned);
    for path in preferences.places.iter().map(PathBuf::from) {
        if !places.iter().any(|place| place.path == path) && path.is_dir() {
            places.push(chooser_places::Place {
                label: path.file_name().map_or_else(
                    || path.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                ),
                icon: "folder",
                path,
            });
        }
    }
    places
        .into_iter()
        .filter(|place| {
            !preferences
                .places_hidden
                .iter()
                .any(|hidden| Path::new(hidden) == place.path)
        })
        .take(MAX_PLACES)
        .map(|place| folder(place.label, place.icon, place.path))
        .collect()
}

fn recent() -> Vec<Item> {
    let home = chooser_places::home();
    chooser_places::recent()
        .into_iter()
        .filter(|path| {
            !path
                .strip_prefix(&home)
                .unwrap_or(path)
                .components()
                .any(|part| part.as_os_str().as_bytes().starts_with(b"."))
        })
        .filter_map(|path| {
            let identity = FileIdentity::capture(&path).ok()?;
            let name = path.file_name()?.to_string_lossy().into_owned();
            let parent = path.parent()?;
            let within = if parent == home {
                tr("place-home").to_owned()
            } else {
                parent.file_name()?.to_string_lossy().into_owned()
            };
            let query = FileIconQuery::file_name(name.clone());
            let image = query
                .theme_names()
                .iter()
                .find_map(|name| crate::icon_theme::lookup(name, ICON));
            Some(
                Item::new(
                    id("recent", &path),
                    Category::Files,
                    super::catalogue::display_text(&name, 256),
                    super::catalogue::display_text(&within, 256),
                    tr("shell-open"),
                    query.glyph(),
                    Some(Target::File {
                        path,
                        identity: Some(identity),
                        directory: false,
                    }),
                )
                .with_image(image),
            )
        })
        .take(MAX_RECENT)
        .collect()
}

pub fn read(preferences: &Preferences) -> Places {
    Places {
        folders: folders(preferences),
        recent: if preferences.recent {
            recent()
        } else {
            Vec::new()
        },
    }
}

/// Asks for a folder in the desktop's file dialog; `None` when none was picked.
pub async fn choose() -> Option<PathBuf> {
    use iced::futures::StreamExt as _;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    let connection = zbus::Connection::session().await.ok()?;
    let sender = connection
        .unique_name()?
        .trim_start_matches(':')
        .replace('.', "_");
    let token = format!("places{}", std::process::id());
    let handle = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    // Listen before asking, so that a quick answer is not missed.
    let request = zbus::Proxy::new(
        &connection,
        PORTAL,
        handle,
        "org.freedesktop.portal.Request",
    )
    .await
    .ok()?;
    let mut responses = request.receive_signal("Response").await.ok()?;
    let chooser = zbus::Proxy::new(
        &connection,
        PORTAL,
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.FileChooser",
    )
    .await
    .ok()?;
    let options = std::collections::HashMap::from([
        ("handle_token", Value::from(token)),
        ("directory", Value::from(true)),
    ]);
    chooser
        .call::<_, _, OwnedObjectPath>("OpenFile", &("", tr("shell-choose-a-folder"), options))
        .await
        .ok()?;
    let answer: zbus::Message = responses.next().await?;
    let (_, results): (u32, std::collections::HashMap<String, OwnedValue>) =
        answer.body().deserialize().ok()?;
    let uris: Vec<String> = results.get("uris")?.try_clone().ok()?.try_into().ok()?;
    chooser_places::file_uri(uris.first()?)
}
