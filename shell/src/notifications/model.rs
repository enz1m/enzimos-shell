use super::{
    origin::Origin,
    payload::{Draft, Image, Urgency},
    server::{LOG_OUT, RESTART, UPDATE_RESTART},
    toast::Toast,
};
use enzimos_shell::i18n::tr;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

pub const MAX_ACTIVE: usize = 64;
pub const MAX_PER_APP: usize = 16;
pub const MAX_HISTORY: usize = 256;
const MAX_WAIT_MS: u64 = 8 * 24 * 60 * 60 * 1000;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    Allow,
    Block,
    Priority,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    pub alerts: super::alert_sound::Preferences,
    pub dnd: bool,
    pub allow_critical: bool,
    pub hold_fullscreen: bool,
    /// Whether pop-ups are rows of one panel, which has room for a sender's burst.
    pub rows: bool,
    pub toast_ms: u32,
    pub rules: BTreeMap<String, Rule>,
    pub history: bool,
    pub history_generation: u64,
    pub history_minutes: u32,
    pub history_mib: u32,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            alerts: Default::default(),
            dnd: false,
            allow_critical: false,
            hold_fullscreen: true,
            rows: false,
            toast_ms: 5000,
            rules: BTreeMap::new(),
            history: false,
            history_generation: 0,
            history_minutes: 7 * 24 * 60,
            history_mib: 8,
        }
    }
}
impl Policy {
    pub fn validate(&self) -> Result<(), String> {
        if !(1000..=30000).contains(&self.toast_ms)
            || !(1..=30 * 24 * 60).contains(&self.history_minutes)
            || !(1..=16).contains(&self.history_mib)
            || self.rules.len() > 128
            || self.rules.keys().any(|key| {
                !key.strip_prefix("exe:").is_some_and(|hash| {
                    hash.len() == 64
                        && hash
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                })
            })
        {
            return Err(tr("shell-invalid-notification-policy").into());
        }
        Ok(())
    }
    pub fn rule(&self, principal: &str) -> Rule {
        self.rules.get(principal).copied().unwrap_or(Rule::Allow)
    }
    pub fn toast(&self, principal: &str, urgency: Urgency) -> bool {
        let rule = self.rule(principal);
        rule != Rule::Block
            && (!self.dnd
                || rule == Rule::Priority
                || self.allow_critical && urgency == Urgency::Critical)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    pub epoch: u64,
    pub id: u32,
    pub revision: u64,
}
#[derive(Clone)]
pub struct Notification {
    pub key: Key,
    pub origin: Origin,
    pub draft: Draft,
    pub received_ms: u64,
    /// The arrival time on the local monotonic clock.
    pub received_at: Instant,
    pub updated_ms: u64,
    pub unread: bool,
    pub expires: Option<Instant>,
    pub toast: Toast,
    /// The wall time at which a message put off for later comes back.
    pub later: Option<u64>,
}
impl Notification {
    /// Whether a person can put this off: a message from an app, not a
    /// notice that follows the state of something.
    pub fn can_wait(&self) -> bool {
        !self.origin.is_internal()
            && !self.draft.ringing
            && !self.draft.transient
            && !self.draft.resident
            && self.draft.value.is_none()
            && !self.draft.on_call
    }
    /// Whether it asks for a restart or a log-out. The desktop posts it again
    /// for as long as that is needed, so an old one says nothing.
    pub fn asks_to_restart(&self) -> bool {
        self.origin.is_internal()
            && [UPDATE_RESTART, RESTART, LOG_OUT]
                .iter()
                .any(|action| self.draft.permits_action(action))
    }
    /// Whether it goes when all are cleared. An alarm and a call wait for
    /// their own answer.
    pub fn clears_with_others(&self) -> bool {
        !self.draft.ringing && !self.draft.on_call && self.later.is_none()
    }
    /// Whether it follows something that goes on: a call, or progress.
    pub fn is_live(&self) -> bool {
        !self.origin.is_gone()
            && !self.draft.ringing
            && !self.draft.transient
            && (self.draft.on_call || self.draft.value.is_some_and(|value| value < 100))
    }
    pub fn is_ringing(&self) -> bool {
        self.draft.ringing
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    Expired = 1,
    Dismissed = 2,
    Application = 3,
    Unspecified = 4,
}
#[derive(Clone)]
pub struct Closed {
    pub origin: Origin,
    pub id: u32,
    pub reason: CloseReason,
}
#[derive(Clone)]
pub struct Archived {
    pub id: u64,
    pub principal: String,
    pub source: String,
    pub summary: String,
    pub body: String,
    pub image: Option<Image>,
    pub received_ms: u64,
    pub closed_ms: u64,
    pub reason: CloseReason,
}
impl Archived {
    pub(super) fn current(notification: &Notification) -> Self {
        Self {
            id: 0,
            principal: notification.origin.principal.clone(),
            source: notification.origin.label.clone(),
            summary: notification.draft.summary.clone(),
            body: notification.draft.body.clone(),
            image: notification.draft.image.clone(),
            received_ms: notification.received_ms,
            closed_ms: notification.updated_ms,
            reason: CloseReason::Unspecified,
        }
    }
    /// The archived form of [`Origin::group`](super::origin::Origin::group).
    pub fn group(&self) -> (&str, &str) {
        (&self.principal, &self.source)
    }
    pub fn bytes(&self) -> usize {
        self.principal.len()
            + self.source.len()
            + self.summary.len()
            + self.body.len()
            + self
                .image
                .as_ref()
                .map_or(0, |image| image.pixels().0.len())
    }
}
pub struct Posted {
    pub id: u32,
    pub notification: Option<Arc<Notification>>,
    pub toast: bool,
    pub closed: Vec<Closed>,
}
#[derive(Clone)]
pub enum Action {
    Invoke(String),
    Reply(String),
}
pub struct Dispatch {
    pub origin: Origin,
    pub id: u32,
    pub action: Action,
}
pub struct Model {
    epoch: u64,
    next_id: u32,
    revision: u64,
    next_history: u64,
    history_initialized: bool,
    policy: Policy,
    active: BTreeMap<u32, Arc<Notification>>,
    history: VecDeque<Archived>,
    dirty: bool,
}
impl Model {
    pub fn new(epoch: u64, policy: Policy) -> Result<Self, String> {
        policy.validate()?;
        Ok(Self {
            epoch,
            next_id: 0,
            revision: 0,
            next_history: 0,
            history_initialized: false,
            policy,
            active: BTreeMap::new(),
            history: VecDeque::new(),
            dirty: true,
        })
    }
    pub(crate) fn restore_history(
        &mut self,
        records: Vec<Archived>,
        now_ms: u64,
    ) -> Result<(), String> {
        if self.history_initialized || !self.history.is_empty() || self.next_history != 0 {
            return Err(tr("shell-notification-history-was-already-initialized").into());
        }
        self.history_initialized = true;
        for mut record in super::archive::bounded(records, &self.policy, now_ms) {
            self.next_history = self
                .next_history
                .checked_add(1)
                .ok_or_else(|| tr("shell-notification-history-identities-exhausted"))?;
            record.id = self.next_history;
            self.history.push_back(record);
        }
        self.dirty = true;
        Ok(())
    }
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }
    pub fn active(&self) -> impl Iterator<Item = &Arc<Notification>> {
        self.active.values()
    }
    pub fn history(&self) -> &VecDeque<Archived> {
        &self.history
    }
    pub fn policy(&self) -> &Policy {
        &self.policy
    }
    pub fn is_active(&self, id: u32) -> bool {
        self.active.contains_key(&id)
    }
    pub fn get(&self, key: Key) -> Option<&Arc<Notification>> {
        self.active
            .get(&key.id)
            .filter(|notification| notification.key == key)
    }
    fn archive(&mut self, notification: &Notification, reason: CloseReason, wall_ms: u64) {
        if !self.policy.history || notification.draft.transient || notification.asks_to_restart() {
            return;
        }
        let Some(id) = self.next_history.checked_add(1) else {
            return;
        };
        self.next_history = id;
        self.history.push_front(Archived {
            id,
            principal: notification.origin.principal.clone(),
            source: notification.origin.label.clone(),
            summary: notification.draft.summary.clone(),
            body: notification.draft.body.clone(),
            image: notification.draft.image.clone(),
            received_ms: notification.received_ms,
            closed_ms: wall_ms,
            reason,
        });
        self.prune_history(wall_ms);
    }
    fn remove(
        &mut self,
        id: u32,
        reason: CloseReason,
        wall_ms: u64,
        archive: bool,
    ) -> Option<Closed> {
        let notification = self.active.remove(&id)?;
        self.dirty = true;
        if archive {
            self.archive(&notification, reason, wall_ms);
        }
        Some(Closed {
            origin: notification.origin.clone(),
            id,
            reason,
        })
    }
    pub fn post(
        &mut self,
        origin: Origin,
        draft: Draft,
        now: Instant,
        wall_ms: u64,
        fullscreen: bool,
    ) -> Result<Posted, String> {
        self.post_with_banner(
            origin,
            draft,
            now,
            wall_ms,
            !self.policy.hold_fullscreen || !fullscreen,
        )
    }

    pub(super) fn post_with_banner(
        &mut self,
        origin: Origin,
        draft: Draft,
        now: Instant,
        wall_ms: u64,
        banner: bool,
    ) -> Result<Posted, String> {
        let previous = self.active.get(&draft.replaces);
        if previous.is_some_and(|old| !old.origin.same_sender(&origin)) {
            return Err(tr("shell-notification-belongs-to-another-sender").into());
        }
        let id = match previous {
            Some(old) => old.key.id,
            None => self
                .next_id
                .checked_add(1)
                .ok_or_else(|| tr("shell-notification-identities-exhausted"))?,
        };
        let received_ms = previous.map_or(wall_ms, |old| old.received_ms);
        // A call counts from when it is answered.
        let received_at = previous
            .filter(|old| old.draft.on_call == draft.on_call)
            .map_or(now, |old| old.received_at);
        let revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| tr("shell-notification-revisions-exhausted"))?;
        let mut closed = Vec::new();
        if previous.is_none() {
            self.next_id = id;
        }
        if self.policy.rule(&origin.principal) == Rule::Block && !draft.ringing {
            self.dirty |= self.active.remove(&id).is_some();
            closed.push(Closed {
                origin,
                id,
                reason: CloseReason::Dismissed,
            });
            return Ok(Posted {
                id,
                notification: None,
                toast: false,
                closed,
            });
        }
        if !self.active.contains_key(&id) {
            if self
                .active
                .values()
                .filter(|n| n.origin.principal == origin.principal)
                .count()
                >= MAX_PER_APP
            {
                let oldest = self
                    .active
                    .values()
                    .filter(|n| n.origin.principal == origin.principal && !n.draft.ringing)
                    .min_by_key(|n| (n.later.is_some(), n.key.revision))
                    .expect("the active set exceeds its nonzero capacity")
                    .key
                    .id;
                closed.extend(self.remove(oldest, CloseReason::Unspecified, wall_ms, true));
            }
            if self.active.len() >= MAX_ACTIVE {
                let oldest = self
                    .active
                    .values()
                    .filter(|n| !n.draft.ringing)
                    .min_by_key(|n| (n.later.is_some(), n.key.revision))
                    .expect("the active set exceeds its nonzero capacity")
                    .key
                    .id;
                closed.extend(self.remove(oldest, CloseReason::Unspecified, wall_ms, true));
            }
        }
        let timeout_ms = match draft.timeout_ms {
            0 => None,
            -1 if draft.transient => Some(self.policy.toast_ms),
            -1 => Some(24 * 60 * 60 * 1000),
            value => Some((value as u32).min(24 * 60 * 60 * 1000)),
        };
        // Keep a burst in the center without displacing a banner under the pointer.
        // Transient notices have no history and must not disappear into the group.
        let grouped = draft.replaces == 0
            && draft.timeout_ms <= 0
            && !draft.transient
            && !origin.is_internal()
            && self.policy.rule(&origin.principal) == Rule::Allow
            && self.active.values().any(|entry| {
                entry.origin.principal == origin.principal
                    && !entry.draft.transient
                    && entry.draft.urgency != Urgency::Critical
                    && entry.toast.visible(now)
            });
        let held = (!banner || grouped && !self.policy.rows) && draft.urgency != Urgency::Critical;
        let toast = draft.ringing || !held && self.policy.toast(&origin.principal, draft.urgency);
        self.revision = revision;
        self.dirty = true;
        let expires = timeout_ms.map(|ms| now + Duration::from_millis(ms.into()));
        let toast_deadline = now
            + if draft.ringing {
                Duration::from_secs(24 * 60 * 60)
            } else {
                Duration::from_millis(self.policy.toast_ms.into())
            };
        let toast_until =
            toast.then(|| expires.map_or(toast_deadline, |at| at.min(toast_deadline)));
        let notification = Arc::new(Notification {
            key: Key {
                epoch: self.epoch,
                id,
                revision,
            },
            origin,
            draft,
            received_ms,
            received_at,
            updated_ms: wall_ms,
            unread: true,
            expires,
            toast: Toast::new(toast_until),
            later: None,
        });
        self.active.insert(id, std::sync::Arc::clone(&notification));
        Ok(Posted {
            id,
            notification: Some(notification),
            toast: toast && !grouped,
            closed,
        })
    }
    pub fn authorize(&self, key: Key, action: Action) -> Result<Dispatch, String> {
        self.authorize_at(key, action, Instant::now())
    }
    fn authorize_at(&self, key: Key, action: Action, now: Instant) -> Result<Dispatch, String> {
        let notification = self
            .get(key)
            .filter(|notification| notification.expires.is_none_or(|at| at > now))
            .ok_or_else(|| tr("shell-notification-changed-expired-or-closed"))?;
        if self.policy.rule(&notification.origin.principal) == Rule::Block
            && !notification.draft.ringing
        {
            return Err(tr("shell-notification-app-is-blocked").into());
        }
        match &action {
            Action::Invoke(action) if notification.draft.permits_action(action) => (),
            Action::Reply(text)
                if notification.draft.reply.is_some()
                    && !text.trim().is_empty()
                    && text.len() <= 16384
                    && text.chars().count() <= 4096
                    && !text.contains('\0') => {}
            _ => {
                return Err(tr("shell-notification-action-is-unavailable-or-invalid").into());
            }
        }
        Ok(Dispatch {
            origin: notification.origin.clone(),
            id: key.id,
            action,
        })
    }
    pub fn action_delivered(&mut self, key: Key, wall_ms: u64) -> Option<Closed> {
        let notification = self.get(key)?;
        if notification.draft.resident {
            self.mark_read(key);
            None
        } else {
            self.remove(key.id, CloseReason::Dismissed, wall_ms, true)
        }
    }
    pub fn mark_read(&mut self, key: Key) {
        if self
            .get(key)
            .is_some_and(|notification| notification.unread && !notification.draft.ringing)
            && let Some(notification) = self.active.get_mut(&key.id)
        {
            self.dirty = true;
            let notification = Arc::make_mut(notification);
            notification.unread = false;
            notification.toast.clear();
        }
    }
    /// Puts a message away until `until_ms`; `desktop` is what opens its app
    /// should the app have closed by then.
    pub fn postpone(
        &mut self,
        key: Key,
        until_ms: u64,
        wall_ms: u64,
        desktop: Option<std::path::PathBuf>,
    ) {
        if until_ms <= wall_ms
            || until_ms - wall_ms > MAX_WAIT_MS
            || !self.get(key).is_some_and(|entry| entry.can_wait())
        {
            return;
        }
        if let Some(entry) = self.active.get_mut(&key.id) {
            let entry = Arc::make_mut(entry);
            entry.later = Some(until_ms);
            entry.unread = false;
            entry.expires = None;
            entry.toast.clear();
            if entry.origin.desktop.is_none() {
                entry.origin.desktop = desktop;
            }
            self.dirty = true;
        }
    }
    /// Takes back the messages an earlier session put off.
    pub(crate) fn restore_later(&mut self, entries: Vec<super::later::Entry>, now: Instant) {
        for entry in entries.into_iter().take(MAX_ACTIVE) {
            let (Some(id), Some(revision)) =
                (self.next_id.checked_add(1), self.revision.checked_add(1))
            else {
                return;
            };
            if self.policy.rule(&entry.origin.principal) == Rule::Block {
                continue;
            }
            self.next_id = id;
            self.revision = revision;
            self.dirty = true;
            self.active.insert(
                id,
                Arc::new(Notification {
                    key: Key {
                        epoch: self.epoch,
                        id,
                        revision,
                    },
                    origin: entry.origin,
                    draft: entry.draft,
                    received_ms: entry.received_ms,
                    received_at: now,
                    updated_ms: entry.received_ms,
                    unread: false,
                    expires: None,
                    toast: Toast::default(),
                    later: Some(entry.until_ms),
                }),
            );
        }
    }
    /// The messages whose time has come.
    pub fn due(&self, wall_ms: u64) -> Vec<Arc<Notification>> {
        self.active
            .values()
            .filter(|entry| entry.later.is_some_and(|until| until <= wall_ms))
            .cloned()
            .collect()
    }
    /// Shows a put-off message as if it had just arrived, and says whether it
    /// pops up. Without its sender only its words and its app are left.
    pub fn bring_back(&mut self, id: u32, sender_gone: bool, now: Instant, banner: bool) -> bool {
        let Some(revision) = self.revision.checked_add(1) else {
            return false;
        };
        let Some(entry) = self.active.get_mut(&id) else {
            return false;
        };
        let entry = Arc::make_mut(entry);
        let toast = banner
            && self
                .policy
                .toast(&entry.origin.principal, entry.draft.urgency);
        self.revision = revision;
        self.dirty = true;
        entry.key.revision = revision;
        entry.later = None;
        entry.unread = true;
        entry.received_at = now;
        entry.expires = Some(now + Duration::from_secs(24 * 60 * 60));
        entry.toast =
            Toast::new(toast.then(|| now + Duration::from_millis(self.policy.toast_ms.into())));
        if sender_gone {
            entry.origin.leave();
            entry.draft.actions.clear();
            entry.draft.reply = None;
        }
        toast
    }
    pub fn hold_toasts(&mut self, keys: &[Key], now: Instant) {
        let keys: BTreeSet<_> = keys.iter().take(MAX_ACTIVE).copied().collect();
        for notification in self.active.values_mut() {
            let enabled = keys.contains(&notification.key)
                && notification.unread
                && notification.expires.is_none_or(|until| until > now);
            let mut toast = notification.toast;
            self.dirty |= toast.hold(enabled, now);
            if toast != notification.toast {
                Arc::make_mut(notification).toast = toast;
            }
        }
    }
    pub fn dismiss(&mut self, key: Key, wall_ms: u64) -> Option<Closed> {
        self.get(key)?;
        self.remove(key.id, CloseReason::Dismissed, wall_ms, true)
    }
    /// Closes a notification its sender has superseded, without keeping it in history.
    pub fn withdraw(&mut self, id: u32, wall_ms: u64) -> Option<Closed> {
        self.remove(id, CloseReason::Application, wall_ms, false)
    }
    pub fn close_from_app(
        &mut self,
        origin: &Origin,
        id: u32,
        wall_ms: u64,
    ) -> Result<Option<Closed>, String> {
        if self
            .active
            .get(&id)
            .is_some_and(|notification| !notification.origin.same_sender(origin))
        {
            return Err(tr("shell-notification-belongs-to-another-sender").into());
        }
        Ok(self.remove(id, CloseReason::Application, wall_ms, true))
    }
    /// Whether a notification is showing, so expiry and toast motion need ticks.
    pub fn has_active(&self) -> bool {
        self.active.values().any(|entry| entry.later.is_none())
    }
    pub fn expire(&mut self, now: Instant, wall_ms: u64) -> Vec<Closed> {
        let expired: Vec<_> = self
            .active
            .values()
            .filter(|notification| notification.expires.is_some_and(|at| at <= now))
            .map(|notification| notification.key.id)
            .collect();
        let closed = expired
            .into_iter()
            .filter_map(|id| self.remove(id, CloseReason::Expired, wall_ms, true))
            .collect();
        for notification in self.active.values_mut() {
            let mut toast = notification.toast;
            if toast.advance(now) {
                Arc::make_mut(notification).toast = toast;
                self.dirty = true;
            }
        }
        self.prune_history(wall_ms);
        closed
    }
    pub fn set_policy(&mut self, policy: Policy, wall_ms: u64) -> Result<Vec<Closed>, String> {
        policy.validate()?;
        if policy == self.policy {
            return Ok(Vec::new());
        }
        self.dirty = true;
        if policy.history_generation != self.policy.history_generation || !policy.history {
            self.history.clear();
        }
        self.policy = policy;
        let blocked: Vec<_> = self
            .active
            .values()
            .filter(|notification| {
                self.policy.rule(&notification.origin.principal) == Rule::Block
                    && !notification.draft.ringing
            })
            .map(|notification| notification.key.id)
            .collect();
        let closed = blocked
            .into_iter()
            .filter_map(|id| self.remove(id, CloseReason::Dismissed, wall_ms, false))
            .collect();
        for notification in self.active.values_mut() {
            if !notification.draft.ringing
                && !self
                    .policy
                    .toast(&notification.origin.principal, notification.draft.urgency)
            {
                Arc::make_mut(notification).toast.clear();
            }
        }
        self.prune_history(wall_ms);
        Ok(closed)
    }
    pub fn clear_history(&mut self) {
        self.dirty |= !self.history.is_empty();
        self.history.clear();
    }
    fn prune_history(&mut self, wall_ms: u64) {
        let before = self.history.len();
        self.history.retain(|entry| {
            super::archive::within_retention(entry.closed_ms, wall_ms, self.policy.history_minutes)
        });
        let mut bytes: usize = self.history.iter().map(Archived::bytes).sum();
        while self.history.len() > MAX_HISTORY
            || bytes > self.policy.history_mib as usize * 1024 * 1024
        {
            if let Some(entry) = self.history.pop_back() {
                bytes -= entry.bytes();
            } else {
                break;
            }
        }
        self.dirty |= self.history.len() != before;
    }
}
