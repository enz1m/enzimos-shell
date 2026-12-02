use crate::{Message as ShellMessage, Shell, plugin_panel};
use enzui_shell::clipboard::transport::Authority;
use enzui_shell::i18n::tr;
use enzui_shell::{
    notifications::server::Snapshot,
    plugins::{
        budget::MAX_WORKERS,
        notifications::Feed,
        service::{Command, Owner},
    },
};
use iced::{Subscription, Task};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc, time::Duration};

const BUSY: &str = "Notification feed is busy; latest state is pending";

struct Watcher {
    owner: Owner,
    authority: Arc<Authority>,
    feed: Feed,
    sent: Option<Value>,
}
#[derive(Default)]
pub(super) struct State {
    watchers: BTreeMap<String, Watcher>,
    // A full channel left a watcher behind the latest snapshot.
    behind: bool,
}
impl State {
    pub(super) fn clear(&mut self) {
        self.watchers.clear();
        self.behind = false;
    }
    pub(super) fn revoke(&mut self, owner: &Owner) {
        if self
            .watchers
            .get(&owner.id)
            .is_some_and(|watcher| watcher.owner == *owner)
        {
            self.watchers.remove(&owner.id);
        }
    }
    fn prune(&mut self) {
        self.watchers
            .retain(|_, watcher| watcher.authority.is_active());
    }
    fn subscribe(
        &mut self,
        owner: Owner,
        authority: Arc<Authority>,
        enabled: bool,
    ) -> Result<(), String> {
        self.prune();
        if !authority.is_active() {
            return Err(tr("shell-notification-feed-authority-changed").into());
        }
        if self
            .watchers
            .get(&owner.id)
            .is_some_and(|watcher| watcher.owner != owner)
        {
            return Err(tr("shell-notification-feed-owner-changed").into());
        }
        if !enabled {
            self.revoke(&owner);
            return Ok(());
        }
        if let Some(watcher) = self.watchers.get_mut(&owner.id) {
            watcher.sent = None;
            return Ok(());
        }
        if self.watchers.len() >= MAX_WORKERS {
            return Err(tr("shell-notification-feed-is-busy").into());
        }
        self.watchers.insert(
            owner.id.clone(),
            Watcher {
                owner,
                authority,
                feed: Feed::new()?,
                sent: None,
            },
        );
        Ok(())
    }
    fn publish(
        &mut self,
        snapshot: Option<&Snapshot>,
        channel: &tokio::sync::mpsc::Sender<Command>,
    ) -> Result<(), String> {
        self.prune();
        let mut failed = Vec::new();
        let mut error = None;
        self.behind = false;
        for watcher in self.watchers.values_mut() {
            let data = match watcher.feed.frame(snapshot) {
                Ok(data) => data,
                Err(reason) => {
                    failed.push(watcher.owner.clone());
                    error = Some(reason);
                    continue;
                }
            };
            if watcher.sent.as_ref() == Some(&data) || !watcher.authority.is_active() {
                continue;
            }
            if channel
                .try_send(Command::Provider {
                    owner: watcher.owner.clone(),
                    data: data.clone(),
                })
                .is_ok()
            {
                watcher.sent = Some(data);
            } else {
                self.behind = true;
                error = Some(BUSY.into());
            }
        }
        for owner in failed {
            self.revoke(&owner);
        }
        error.map_or(Ok(()), Err)
    }
}
impl Shell {
    pub(super) fn plugin_notification_subscription(&self) -> Subscription<ShellMessage> {
        // Snapshots publish as they arrive; the timer only retries a full channel.
        if self.plugin.notifications.watchers.is_empty() || !self.plugin.notifications.behind {
            return Subscription::none();
        }
        iced::time::every(Duration::from_millis(500))
            .map(|_| ShellMessage::Plugin(plugin_panel::Message::NotificationTick))
    }
    pub(super) fn plugin_notifications_publish(&mut self) -> Task<ShellMessage> {
        self.plugin.notifications.prune();
        if let Some(channel) = &self.plugin.channel {
            match self
                .plugin
                .notifications
                .publish(self.notification.snapshot(), channel)
            {
                Err(error) => self.plugin.error = Some(error),
                Ok(()) if self.plugin.error.as_deref() == Some(BUSY) => self.plugin.error = None,
                Ok(()) => (),
            }
        }
        Task::none()
    }
    pub(super) fn plugin_notification_subscribe(
        &mut self,
        owner: Owner,
        id: u64,
        enabled: bool,
        authority: Arc<Authority>,
    ) -> Task<ShellMessage> {
        match self
            .plugin
            .notifications
            .subscribe(owner.clone(), authority, enabled)
        {
            Ok(()) => {
                self.plugin_reply(owner.clone(), id, true, "");
                if enabled {
                    self.plugin_notifications_publish()
                } else {
                    self.plugin_command(Command::Provider {
                        owner,
                        data: json!({"provider":"notifications","event":"paused","items":[]}),
                    });
                    Task::none()
                }
            }
            Err(error) => {
                self.plugin_reply(owner, id, false, &error);
                Task::none()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_channel_keeps_the_retry_armed_until_delivery() {
        let mut state = State::default();
        let owner = Owner {
            id: "fixture.notifications".into(),
            activation: 1,
            run: 1,
        };
        state
            .subscribe(owner, Arc::new(Authority::new(true)), true)
            .unwrap();
        let (channel, mut receiver) = tokio::sync::mpsc::channel(1);
        channel.try_send(Command::Refresh).ok().unwrap();
        assert_eq!(state.publish(None, &channel), Err(BUSY.into()));
        assert!(state.behind);
        receiver.try_recv().unwrap();
        state.publish(None, &channel).unwrap();
        assert!(!state.behind);
        assert!(matches!(receiver.try_recv(), Ok(Command::Provider { .. })));
    }
}
