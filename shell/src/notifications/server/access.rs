use super::*;
use crate::web_apps::validate_flatpak_app_id as valid;
use std::fs;

fn home(key: &str, fallback: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(fallback)))
        .map(|p| p.join("enzim-store"))
}

fn read(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    (meta.is_file() && meta.len() <= 256 * 1024).then(|| fs::read_to_string(path).ok())?
}

pub(super) type Changes = Vec<(String, String, Vec<String>)>;

fn installations() -> [(Option<PathBuf>, Option<PathBuf>); 2] {
    let user = std::env::var_os("FLATPAK_USER_DIR")
        .map(PathBuf::from)
        .or_else(|| home("XDG_DATA_HOME", ".local/share").map(|p| p.with_file_name("flatpak")));
    let system = std::env::var_os("FLATPAK_SYSTEM_DIR")
        .map_or_else(|| PathBuf::from("/var/lib/flatpak"), PathBuf::from);
    [
        (home("XDG_STATE_HOME", ".local/state"), user),
        (Some("/var/lib/enzim-store".into()), Some(system)),
    ]
}

// Arm before scanning. Flatpak touches .changed after deployment and removal.
pub(super) fn events() -> impl iced::futures::Stream<Item = ()> {
    use super::super::memory::{wake, watch_entries};
    use iced::futures::stream::{self, FuturesUnordered};
    stream::unfold(None, |previous: Option<FuturesUnordered<_>>| async move {
        if let Some(mut watches) = previous {
            if let Some(delay) = quiet_time() {
                let _ = tokio::time::timeout(delay, watches.next()).await;
            } else {
                let _ = watches.next().await?;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        let watches = FuturesUnordered::new();
        for path in installations()
            .into_iter()
            .flat_map(|(state, root)| [state, root])
            .chain([home("XDG_DATA_HOME", ".local/share")])
            .flatten()
        {
            if let Some(fd) = path.ancestors().find_map(|dir| watch_entries(dir).ok()) {
                watches.push(async move { wake(&fd).await });
            }
        }
        Some(((), Some(watches)))
    })
}

fn quiet_time() -> Option<Duration> {
    let path = home("XDG_DATA_HOME", ".local/share")?.join("permission-notice");
    let age = fs::symlink_metadata(path)
        .ok()?
        .modified()
        .ok()?
        .elapsed()
        .ok()?;
    Duration::from_secs(10).checked_sub(age)
}

fn claim() -> Option<Changes> {
    let data = home("XDG_DATA_HOME", ".local/share")?;
    let path = data.join("permission-claimed");
    if !path.exists() {
        if quiet_time().is_some() {
            return None;
        }
        fs::rename(data.join("permission-notice"), &path).ok()?;
    }
    let changes = read(&path)
        .and_then(|raw| serde_json::from_str::<Changes>(&raw).ok())
        .filter(|items| !items.is_empty() && items.iter().all(|(id, _, _)| valid(id)));
    if changes.is_none() {
        eprintln!("Discarding unreadable or invalid Store permission notice");
    }
    let _ = fs::remove_file(path);
    changes
}

fn name(id: &str, supplied: &str) -> String {
    let raw = if supplied.is_empty() || supplied == id {
        crate::search::catalogue::name_for_app_id(id).unwrap_or_default()
    } else {
        supplied.to_owned()
    };
    let line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    super::super::payload::text(&line.chars().take(80).collect::<String>(), 80, false)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| tr("shell-app").into())
}

#[derive(Default)]
struct Updates {
    unread: Changes,
    notices: Vec<(Draft, Option<PathBuf>)>,
    waiting: Vec<String>,
}

fn notices(mut unread: Changes) -> Updates {
    let mut updates = Updates::default();
    let notices = &mut updates.notices;
    if let Some(changes) = claim() {
        for change in changes {
            if let Some(old) = unread.iter_mut().find(|old| old.0 == change.0) {
                for title in change.2 {
                    if !old.2.contains(&title) {
                        old.2.push(title);
                    }
                }
            } else {
                unread.push(change);
            }
        }
        updates.unread = unread;
        let changes = &updates.unread;
        let names = changes
            .iter()
            .map(|(id, supplied, _)| name(id, supplied))
            .collect::<Vec<_>>();
        let draft = if let [(id, _, titles)] = changes.as_slice() {
            settings_draft(
                &format!("permissions:{id}"),
                crate::tr!("shell-access-changed", "app" => names[0].clone()),
                titles.join(", "),
            )
        } else {
            settings_draft(
                "permissions:",
                crate::tr!("shell-access-batch", "count" => changes.len()),
                names.join(", "),
            )
        };
        notices.push((draft, None));
    }
    let Some(state) = home("XDG_STATE_HOME", ".local/state") else {
        return updates;
    };
    for (scope, (folder, root)) in ["user", "system"].into_iter().zip(installations()) {
        let (Some(folder), Some(root)) = (folder, root) else {
            continue;
        };
        let Some(list) = read(&folder.join("flatpak-updates.waiting")) else {
            continue;
        };
        for line in list.lines() {
            let mut fields = line.split_whitespace();
            let (Some(id), Some(commit), Some(base)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            if !valid(id)
                || [commit, base]
                    .iter()
                    .any(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
                || !fs::read_link(root.join("app").join(id).join("current/active"))
                    .is_ok_and(|active| active == Path::new(base))
            {
                continue;
            }
            updates.waiting.push(format!("review:{id}"));
            let receipt = state.join(scope).join(id).join(commit);
            if receipt.exists() {
                continue;
            }
            let mut draft = system_draft();
            draft.summary = name(id, "");
            draft.body = tr("shell-access-waiting").into();
            draft.suppress_sound = true;
            draft.actions = vec![
                button("default", "shell-review"),
                button(&format!("review:{id}"), "shell-review"),
            ];
            notices.push((draft, Some(receipt)));
        }
    }
    updates
}

impl Service {
    pub(super) async fn access_notices(&mut self) -> Result<(), String> {
        let previous = self
            .model
            .active()
            .find(|entry| {
                entry.unread
                    && entry.origin.is_internal()
                    && entry
                        .draft
                        .actions
                        .iter()
                        .any(|a| a.key.starts_with("permissions:"))
            })
            .map(|entry| entry.key.id);
        if previous.is_none() {
            self.unread_access.clear();
        }
        let unread = self.unread_access.clone();
        let Ok(updates) = tokio::task::spawn_blocking(move || notices(unread)).await else {
            return Ok(());
        };
        let stale: Vec<_> = self
            .model
            .active()
            .filter(|entry| entry.origin.is_internal())
            .filter(|entry| {
                entry
                    .draft
                    .actions
                    .iter()
                    .any(|a| a.key.starts_with("review:") && !updates.waiting.contains(&a.key))
            })
            .map(|entry| entry.key.id)
            .collect();
        for id in stale {
            self.model.withdraw(id, wall_ms());
        }
        for (mut draft, receipt) in updates.notices {
            draft.timeout_ms = 0;
            if receipt.is_none() {
                draft.replaces = previous.unwrap_or_default();
            } else if let Some(action) = draft.actions.iter().find(|a| a.key.starts_with("review:"))
            {
                draft.replaces = self.active_notice(&action.key).unwrap_or_default();
            }
            let Ok(posted) = self
                .post(Origin::internal("system-software-install")?, draft)
                .await
            else {
                continue;
            };
            close_signals(&self.connection, posted.closed).await?;
            if let Some(path) = receipt {
                if let Some(parent) = path.parent()
                    && fs::create_dir_all(parent).is_ok()
                {
                    let _ = fs::File::create_new(path);
                }
            } else {
                self.unread_access.clone_from(&updates.unread);
            }
        }
        Ok(())
    }
}

pub(super) fn action(draft: &Draft, key: &str) -> Option<Event> {
    for action in &draft.actions {
        if key != "default" && action.key != key {
            continue;
        }
        if let Some(id) = action.key.strip_prefix("permissions:") {
            if id.is_empty() {
                return Some(Event::Settings("apps/permissions"));
            }
            if valid(id) {
                return Some(Event::AppPermissions(id.into()));
            }
        }
        if let Some(id) = action.key.strip_prefix("review:").filter(|id| valid(id)) {
            return Some(Event::ReviewUpdate(id.into()));
        }
    }
    None
}
