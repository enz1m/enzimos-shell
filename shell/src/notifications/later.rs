//! Messages put off for later, kept in a private file so they outlast the session.

use super::{
    archive::{Record, Storage},
    model::{Archived, MAX_ACTIVE},
    origin::Origin,
    payload::{self, Draft, Urgency},
    server::Snapshot,
};
use enzimos_shell::i18n::tr;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Its sender is gone, so it carries no action and no way to reply.
pub(crate) struct Entry {
    pub(super) origin: Origin,
    pub(super) draft: Draft,
    pub(super) received_ms: u64,
    pub(super) until_ms: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Waiting {
    message: Record,
    until_ms: u64,
    icon: String,
    app_icon: Option<PathBuf>,
    desktop: Option<PathBuf>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    waiting: Vec<Waiting>,
}

impl Waiting {
    fn into_entry(self) -> Result<Entry, String> {
        let entry = self.message.into_entry(0)?;
        let absolute = |path: Option<PathBuf>| path.filter(|path| path.is_absolute());
        Ok(Entry {
            origin: Origin::earlier(
                entry.principal,
                entry.source,
                payload::text(&self.icon, 96, false)?,
                absolute(self.app_icon),
                absolute(self.desktop),
            ),
            draft: Draft {
                app_name: String::new(),
                requested_icon: String::new(),
                desktop_entry: None,
                replaces: 0,
                summary: entry.summary,
                body: entry.body,
                actions: Vec::new(),
                reply: None,
                image: entry.image,
                urgency: Urgency::Normal,
                resident: false,
                suppress_sound: false,
                transient: false,
                timeout_ms: 0,
                value: None,
                on_call: false,
                saved_file: None,
                ringing: false,
            },
            received_ms: entry.received_ms,
            until_ms: self.until_ms,
        })
    }
}

fn storage(settings: &Path) -> Result<Storage, String> {
    Storage::beside(settings, ".later")
}

pub(crate) fn load(settings: &Path) -> Result<Vec<Entry>, String> {
    let Some(bytes) = storage(settings)?.read()? else {
        return Ok(Vec::new());
    };
    let invalid = || tr("shell-notifications-later-invalid").to_owned();
    let document: Document = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if document.version != 1 || document.waiting.len() > MAX_ACTIVE {
        return Err(invalid());
    }
    document
        .waiting
        .into_iter()
        .map(Waiting::into_entry)
        .collect()
}

pub(crate) fn save(settings: &Path, snapshot: &Snapshot) -> Result<(), String> {
    let storage = storage(settings)?;
    let readable = |path: &Option<PathBuf>| path.clone().filter(|path| path.to_str().is_some());
    let waiting: Vec<_> = snapshot
        .active
        .iter()
        .filter_map(|entry| {
            Some(Waiting {
                until_ms: entry.later?,
                message: Record::from_entry(&Archived::current(entry)),
                icon: entry.origin.icon.clone(),
                app_icon: readable(&entry.origin.app_icon),
                desktop: readable(&entry.origin.desktop),
            })
        })
        .collect();
    if waiting.is_empty() {
        return storage.erase();
    }
    let bytes = serde_json::to_vec(&Document {
        version: 1,
        waiting,
    })
    .map_err(|_| tr("shell-cannot-encode-notification-history"))?;
    if storage.read().ok().flatten().as_deref() == Some(bytes.as_slice()) {
        return Ok(());
    }
    storage.write(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notifications::model::{Model, Policy};
    use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Instant};

    #[test]
    fn a_message_put_off_comes_back_in_the_next_session() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let settings = temp.path().join("settings.json");
        let now = Instant::now();
        let draft = Draft::parse((
            "Fixture".into(),
            0,
            String::new(),
            "Summary".into(),
            "Body".into(),
            vec![
                "read".into(),
                "Mark as read".into(),
                "inline-reply".into(),
                String::new(),
            ],
            Default::default(),
            -1,
        ))
        .unwrap();
        let mut model = Model::new(1, Policy::default()).unwrap();
        let key = model
            .post(Origin::fixture("Fixture", 1), draft, now, 1_000, false)
            .unwrap()
            .notification
            .unwrap()
            .key;
        model.postpone(key, 5_000, 1_000, Some("/fixture/app.desktop".into()));
        let mut snapshot = Snapshot::empty(1, Policy::default());
        snapshot.active = model.active().map(Arc::clone).collect();
        assert!(!snapshot.active[0].unread);
        save(&settings, &snapshot).unwrap();

        let mut model = Model::new(2, Policy::default()).unwrap();
        model.restore_later(load(&settings).unwrap(), now);
        assert!(model.due(4_999).is_empty());
        let due = model.due(5_000);
        assert!(model.bring_back(due[0].key.id, true, now, true));
        let entry = model.active().next().unwrap();
        assert!(entry.unread && entry.later.is_none() && entry.toast.visible(now));
        assert!(entry.draft.actions.is_empty() && entry.draft.reply.is_none());
        assert_eq!(entry.draft.body, "Body");
        assert_eq!(
            entry.origin.desktop.as_deref(),
            Some(Path::new("/fixture/app.desktop"))
        );
        snapshot.active = model.active().map(Arc::clone).collect();
        save(&settings, &snapshot).unwrap();
        assert!(load(&settings).unwrap().is_empty());
    }
}
