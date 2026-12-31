use super::*;
use crate::new_access::{self, Check, Update};
use crate::sandbox_policy::{Category, known_access};
use crate::web_apps::validate_flatpak_app_id as valid;

/// Updates to tell of, whenever a round of them is over.
pub(super) fn updates() -> impl iced::futures::Stream<Item = Vec<Update>> {
    use super::super::memory::{wake, watch_entries};
    use iced::futures::stream::{self, FuturesUnordered};
    stream::unfold((), |()| async move {
        loop {
            // Armed before looking, so an update in between is not missed.
            let mut watches = FuturesUnordered::new();
            for (_, path) in new_access::installations() {
                if let Some(fd) = path.ancestors().find_map(|dir| watch_entries(dir).ok()) {
                    watches.push(async move { wake(&fd).await });
                }
            }
            let wait = match new_access::check().await {
                Check::Tell(updates) => return Some((updates, ())),
                Check::Later(wait) => Some(wait),
                Check::Nothing if watches.is_empty() => return None,
                Check::Nothing => None,
            };
            let changed = async {
                match watches.next().await {
                    Some(_) => {}
                    None => std::future::pending().await,
                }
            };
            if let Some(wait) = wait {
                let _ = tokio::time::timeout(wait, changed).await;
            } else {
                changed.await;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    })
}

fn name(id: &str) -> String {
    let raw = crate::search::catalogue::name_for_app_id(id).unwrap_or_default();
    let line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    super::super::payload::text(&line.chars().take(80).collect::<String>(), 80, false)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| tr("shell-app").into())
}

fn title(category: Category, value: &str) -> String {
    let plain = value.split(':').next().unwrap_or(value);
    match known_access(category, plain) {
        Some(known) => known.to_owned(),
        None if category == Category::Filesystems => plain.to_owned(),
        None => tr("shell-access-other").to_owned(),
    }
}

fn draft(changes: &[Update]) -> Draft {
    let mut draft = system_draft();
    let key = if let [update] = changes {
        let app = name(&update.app);
        (draft.summary, draft.body) = match update.access.as_slice() {
            [(Category::SystemBus, value)] if value == "org.freedesktop.Avahi" => {
                let told = crate::tr!("shell-access-can-find-devices", "app" => app.clone());
                (app, told)
            }
            [(Category::Shared, value)] if value == "network" => {
                let told = crate::tr!("shell-access-can-use-network", "app" => app.clone());
                (app, told)
            }
            access => {
                let mut titles: Vec<String> = Vec::new();
                for (category, value) in access {
                    let title = title(*category, value);
                    if !titles.contains(&title) {
                        titles.push(title);
                    }
                }
                (
                    crate::tr!("shell-access-changed", "app" => app),
                    titles.join(", "),
                )
            }
        };
        format!("permissions:{}", update.app)
    } else {
        draft.summary = crate::tr!("shell-access-batch", "count" => changes.len());
        draft.body = changes
            .iter()
            .map(|update| name(&update.app))
            .collect::<Vec<_>>()
            .join(", ");
        "permissions:".to_owned()
    };
    draft.actions = vec![
        button("default", "shell-review"),
        button(&key, "shell-review"),
    ];
    draft.suppress_sound = true;
    draft.timeout_ms = 0;
    draft
}

impl Service {
    /// Notices of earlier versions asked for a review before updating.
    pub(super) fn withdraw_access_reviews(&mut self) {
        let outdated: Vec<_> = self
            .model
            .active()
            .filter(|entry| entry.origin.is_internal())
            .filter(|entry| {
                let mut actions = entry.draft.actions.iter();
                actions.any(|a| a.key.starts_with("review:"))
            })
            .map(|entry| entry.key.id)
            .collect();
        for id in outdated {
            self.model.withdraw(id, wall_ms());
        }
    }

    pub(super) async fn access_notice(&mut self, updates: &[Update]) -> Result<(), String> {
        if let Ok(posted) = self.post(Origin::internal("shield")?, draft(updates)).await {
            close_signals(&self.connection, posted.closed).await?;
        }
        Ok(())
    }
}

pub(super) fn action(draft: &Draft, key: &str) -> Option<Event> {
    draft
        .actions
        .iter()
        .filter(|action| key == "default" || action.key == key)
        .find_map(|action| match action.key.strip_prefix("permissions:")? {
            "" => Some(Event::Settings("apps/permissions")),
            id => valid(id).then(|| Event::AppPermissions(id.into())),
        })
}
