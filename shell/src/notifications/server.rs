mod access;
use super::{
    activation,
    capture::{self, CaptureNotice},
    model::{Action, Archived, Closed, Dispatch, Key, Model, Notification, Policy, Posted},
    origin::Origin,
    payload::{Arguments, Draft, Urgency},
    prompts::{self, Prompts},
    session::Target,
};
use crate::{
    compositor::Compositor,
    desktop_portal::{BUS_NAME, portal_notification},
};
use enzimos_shell::i18n::tr;
use iced::futures::StreamExt;
use std::{
    collections::BTreeMap,
    future::Future,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{mpsc, watch};
use zbus::{
    Connection, MatchRule, Message, MessageStream,
    fdo::RequestNameFlags,
    message::{Flags, Type},
};

pub(super) const UPDATE_RESTART: &str = "update-restart";
const REVIEW_REPAIR: &str = "review-runtime-repair";
const UPDATE_ATTENTION: &str = "update-attention";
const LATER: &str = "later";
const ALARM_SNOOZE: &str = "alarm-snooze";
const ALARM_DISMISS: &str = "alarm-dismiss";
const ALARM_OFF: &str = "alarm-off";
pub(super) const RESTART: &str = "restart";
const BACKUPS: &str = "open-backups";
const SERVERS: &str = "open-servers";
const STORAGE: &str = "open-storage";
const FILES: &str = "open-files";
pub(super) const LOG_OUT: &str = "log-out";
const OPEN_AI_COMPONENTS: &str = "open-ai-components";
const OPEN_DRIVERS: &str = "open-drivers";
const OPEN_MESH: &str = "open-mesh";

pub(crate) const UPDATES: &str = "dev.enzim.Shell.Updates1";
pub const SERVICE: &str = "org.freedesktop.Notifications";
pub const PATH: &str = "/org/freedesktop/Notifications";
const XML: &str = r#"<node><interface name="org.freedesktop.Notifications">
<method name="Notify"><arg name="app_name" type="s" direction="in"/><arg name="replaces_id" type="u" direction="in"/><arg name="app_icon" type="s" direction="in"/><arg name="summary" type="s" direction="in"/><arg name="body" type="s" direction="in"/><arg name="actions" type="as" direction="in"/><arg name="hints" type="a{sv}" direction="in"/><arg name="expire_timeout" type="i" direction="in"/><arg name="id" type="u" direction="out"/></method>
<method name="CloseNotification"><arg name="id" type="u" direction="in"/></method>
<method name="GetCapabilities"><arg name="capabilities" type="as" direction="out"/></method>
<method name="GetServerInformation"><arg name="name" type="s" direction="out"/><arg name="vendor" type="s" direction="out"/><arg name="version" type="s" direction="out"/><arg name="spec_version" type="s" direction="out"/></method>
<signal name="NotificationClosed"><arg name="id" type="u"/><arg name="reason" type="u"/></signal>
<signal name="ActionInvoked"><arg name="id" type="u"/><arg name="action_key" type="s"/></signal>
<signal name="ActivationToken"><arg name="id" type="u"/><arg name="activation_token" type="s"/></signal>
<signal name="NotificationReplied"><arg name="id" type="u"/><arg name="text" type="s"/></signal>
</interface><interface name="dev.enzim.Shell.Updates1">
<method name="Confirm"><arg name="restart" type="b" direction="in"/><arg name="accepted" type="b" direction="out"/></method>
</interface><interface name="org.freedesktop.DBus.Introspectable"><method name="Introspect"><arg name="xml_data" type="s" direction="out"/></method></interface></node>"#;
static NEXT_EPOCH: AtomicU64 = AtomicU64::new(1);
#[derive(Clone)]
pub struct Snapshot {
    pub epoch: u64,
    pub policy: Policy,
    pub active: Vec<Arc<Notification>>,
    pub history: Vec<Archived>,
    pub dropped_frames: u64,
}
impl Snapshot {
    pub fn empty(epoch: u64, policy: Policy) -> Self {
        Self {
            epoch,
            policy,
            active: vec![],
            history: vec![],
            dropped_frames: 0,
        }
    }
}
#[derive(Clone)]
pub enum Command {
    PostCapture(CaptureNotice),
    PostDesktopUpdate,
    UpdateStatus(Option<super::maintenance::Update>),
    Memory(super::memory::Notice),
    LowStorage(bool),
    TemporarySettings(super::maintenance::TemporarySettings),
    Backup(
        Option<crate::backup_notices::Notice>,
        mpsc::Sender<Result<(), String>>,
    ),
    /// Backups to the paired server stopped, or run again with `None`.
    ServerBackup(
        Option<crate::backup_notices::Notice>,
        mpsc::Sender<Result<(), String>>,
    ),
    PostAiComponent(crate::ai_components::Component),
    PostDrivers(crate::hardware_drivers::Notice),
    PostMesh(crate::mesh::Notice),
    /// With `clock_24h`.
    Alarm(crate::alarms::Notice, bool),
    /// Shows the setup work still running, or resolves the notice with `None`.
    SetupWork(Option<crate::system_settings::SetupWork>),
    /// `token` is an XDG activation token from the click, handed to the app
    /// first (`ActivationToken`) so it may raise its window.
    Action {
        key: Key,
        action: Action,
        token: Option<String>,
    },
    Dismiss(Key),
    /// Puts a message off until this wall time in milliseconds.
    Later(Key, u64),
    Read(Vec<Key>),
    HoldToasts(Vec<Key>),
    Policy(Policy),
    ClearHistory,
}
#[derive(Clone)]
pub enum Event {
    Ready(u64),
    PostedCapture(Result<(), String>),
    PostedMaintenance(Result<(), String>),
    PostedAiComponent(Result<(), String>),
    PostedDrivers(Result<(), String>),
    PostedMesh(Result<(), String>),
    PostedSetupWork(Result<(), String>),
    Launch(crate::search::AppTarget),
    AppPermissions(String),
    ReviewRepair,
    Settings(&'static str),
    Confirm(crate::system_controls::Action),
    Action {
        key: Key,
        result: Result<(), String>,
    },
    /// The sender of a clicked notification has gone; its app is to be started instead.
    Reopen {
        key: Key,
        origin: Box<Origin>,
        target: activation::Target,
        token: Option<String>,
    },
    /// A saved capture or its folder was opened in an app.
    OpenedCapture,
    Policy(Result<(), String>),
}
impl std::fmt::Debug for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NotificationServerEvent")
    }
}
#[derive(Default)]
struct Gate(BTreeMap<String, (Instant, u16)>);
impl Gate {
    fn accepts(&mut self, key: &str, now: Instant) -> bool {
        self.0
            .retain(|_, (at, _)| now.duration_since(*at) < Duration::from_secs(1));
        if key.len() > 128 || (!self.0.contains_key(key) && self.0.len() >= 128) {
            return false;
        }
        let (_, count) = self.0.entry(key.into()).or_insert((now, 0));
        if *count >= 32 {
            return false;
        }
        *count += 1;
        true
    }
}
pub fn epoch() -> Result<u64, String> {
    NEXT_EPOCH
        .try_update(Ordering::AcqRel, Ordering::Acquire, |value| {
            value.checked_add(1)
        })
        .map_err(|_| tr("shell-notification-session-identities-exhausted").into())
}
fn wall_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}
async fn write(operation: impl Future<Output = zbus::Result<()>>) -> Result<(), String> {
    tokio::time::timeout(Duration::from_secs(1), operation)
        .await
        .map_err(|_| tr("shell-notification-bus-write-timed-out"))?
        .map_err(|_| tr("shell-notification-bus-write-failed").into())
}
fn expects_reply(message: &Message) -> bool {
    !message
        .primary_header()
        .flags()
        .contains(Flags::NoReplyExpected)
}
async fn failure(
    connection: &Connection,
    message: &Message,
    kind: &str,
    reason: &str,
) -> Result<(), String> {
    if expects_reply(message) {
        write(connection.reply_error(
            &message.header(),
            format!("org.freedesktop.DBus.Error.{kind}"),
            &reason,
        ))
        .await?;
    }
    Ok(())
}
async fn close_signals(connection: &Connection, closed: Vec<Closed>) -> Result<(), String> {
    for closed in closed {
        if closed.origin.is_internal() || closed.origin.is_gone() {
            continue;
        }
        write(connection.emit_signal(
            Some(closed.origin.sender.as_str()),
            PATH,
            SERVICE,
            "NotificationClosed",
            &(closed.id, closed.reason as u32),
        ))
        .await?;
    }
    Ok(())
}
struct Service {
    epoch: u64,
    target: Target,
    root: PathBuf,
    connection: Connection,
    identity: Connection,
    model: Model,
    compositor: Option<Compositor>,
    prompts: Prompts,
    sender_gate: Gate,
    app_gate: Gate,
    portal_notifications: BTreeMap<u32, portal_notification::Delivery>,
    reopen: Option<crate::search::AppTarget>,
    update_status: Option<super::maintenance::Update>,
    setup_notice: Option<u32>,
    setup_recovery: bool,
    alarms: BTreeMap<crate::alarms::Source, u32>,
}
impl Service {
    fn active_notice(&self, action: &str) -> Option<u32> {
        self.model
            .active()
            .find(|entry| entry.origin.is_internal() && entry.draft.permits_action(action))
            .map(|entry| entry.key.id)
    }

    async fn replace_notice(
        &mut self,
        action: &str,
        icon: &str,
        draft: Option<Draft>,
    ) -> Result<(), String> {
        let active = self.active_notice(action);
        let closed = if let Some(mut draft) = draft {
            draft.replaces = active.unwrap_or_default();
            self.post(Origin::internal(icon)?, draft).await?.closed
        } else {
            active
                .and_then(|id| self.model.withdraw(id, wall_ms()))
                .into_iter()
                .collect()
        };
        close_signals(&self.connection, closed).await
    }

    async fn held_by_fullscreen(&self, principal: &str, urgency: Urgency) -> bool {
        let policy = self.model.policy();
        if policy.hold_fullscreen
            && urgency != Urgency::Critical
            && policy.toast(principal, urgency)
            && let Some(compositor) = &self.compositor
        {
            tokio::time::timeout(Duration::from_millis(150), compositor.desktop_fullscreen())
                .await
                .unwrap_or(false)
        } else {
            false
        }
    }

    async fn bring_back_due(&mut self) {
        for entry in self.model.due(wall_ms()) {
            let gone = entry.origin.is_gone()
                || !self.portal_notifications.contains_key(&entry.key.id)
                    && entry
                        .origin
                        .verify(&self.identity, self.target.unit())
                        .await
                        .is_err();
            let held = self
                .held_by_fullscreen(&entry.origin.principal, entry.draft.urgency)
                .await;
            if self
                .model
                .bring_back(entry.key.id, gone, Instant::now(), !held)
                && !entry.draft.suppress_sound
            {
                self.model.policy().alerts.play();
            }
        }
    }

    async fn post(&mut self, origin: Origin, draft: Draft) -> Result<Posted, String> {
        let quiet = origin.is_internal()
            && (draft.permits_action(OPEN_AI_COMPONENTS)
                || draft.permits_action(OPEN_DRIVERS) && !draft.permits_action(RESTART)
                || draft.permits_action(MANAGER) && draft.suppress_sound
                || draft.resident && draft.replaces != 0 && draft.actions.is_empty());
        let policy = self.model.policy();
        let alerts = policy.alerts;
        let may_play = draft.replaces == 0 && !draft.suppress_sound;
        let fullscreen = !quiet
            && self
                .held_by_fullscreen(&origin.principal, draft.urgency)
                .await;
        let posted = if quiet {
            self.model
                .post_with_banner(origin, draft, Instant::now(), wall_ms(), false)?
        } else {
            self.model
                .post(origin, draft, Instant::now(), wall_ms(), fullscreen)?
        };
        if posted.toast && may_play {
            alerts.play();
        }
        Ok(posted)
    }

    // Posts `draft` in place of the capture notice `key` after its action ran.
    async fn replace_capture_notice(
        &mut self,
        key: Key,
        draft: Option<Draft>,
        events: &mpsc::Sender<Event>,
    ) -> Result<(), String> {
        let origin = self.model.get(key).map(|entry| entry.origin.clone());
        let posted = match origin.zip(draft) {
            Some((origin, draft)) => self.post(origin, draft).await,
            None => Err(tr("shell-notification-action-is-unavailable-or-invalid").into()),
        };
        let result = match posted {
            Ok(posted) => close_signals(&self.connection, posted.closed).await,
            Err(error) => Err(error),
        };
        events
            .try_send(Event::Action { key, result })
            .map_err(|_| "Notification consumer is unavailable or busy".into())
    }

    async fn portal_method(
        &mut self,
        message: &Message,
        sender: &str,
        member: &str,
    ) -> Result<(), String> {
        use std::collections::HashMap;
        use zbus::zvariant::OwnedValue;

        let body = message.body();
        let arguments = match member {
            "Add" => body
                .deserialize::<(String, String, String, HashMap<String, OwnedValue>)>()
                .map(|(frontend, app, id, options)| (frontend, app, id, Some(options))),
            "Remove" => body
                .deserialize::<(String, String, String)>()
                .map(|(frontend, app, id)| (frontend, app, id, None)),
            _ => {
                return failure(
                    &self.connection,
                    message,
                    "UnknownMethod",
                    "Unknown notification bridge method",
                )
                .await;
            }
        };
        let Ok((frontend, app_id, id, options)) = arguments else {
            return failure(
                &self.connection,
                message,
                "InvalidArgs",
                "Invalid portal notification arguments",
            )
            .await;
        };
        let mut origin =
            match Origin::enzui_portal(&self.identity, sender, BUS_NAME, &app_id, &id).await {
            Ok(origin) => origin,
            Err(error) => return failure(&self.connection, message, "AccessDenied", &error).await,
        };
        let previous = self
            .model
            .active()
            .find(|entry| {
                entry.origin.same_sender(&origin)
                    && self
                        .portal_notifications
                        .get(&entry.key.id)
                        .is_some_and(|delivery| {
                            delivery.frontend == frontend
                                && delivery.app_id == app_id
                                && delivery.id == id
                        })
            })
            .map(|entry| entry.key.id);
        let closed = if let Some(options) = options {
            if !self.app_gate.accepts(&origin.principal, Instant::now()) {
                return failure(
                    &self.connection,
                    message,
                    "LimitsExceeded",
                    tr("shell-application-notification-rate-exceeded"),
                )
                .await;
            }
            let (mut draft, delivery, icon) =
                match portal_notification::parse(frontend, app_id, id, options) {
                    Ok(parsed) => parsed,
                    Err(error) => {
                        return failure(&self.connection, message, "InvalidArgs", &error).await;
                    }
                };
            draft.replaces = previous.unwrap_or_default();
            if icon.is_some() {
                origin.app_icon = icon;
            }
            let posted = match self.post(origin, draft).await {
                Ok(posted) => posted,
                Err(error) => {
                    return failure(&self.connection, message, "AccessDenied", &error).await;
                }
            };
            if posted.notification.is_some() {
                self.portal_notifications.insert(posted.id, delivery);
            }
            posted.closed
        } else if let Some(previous) = previous {
            match self.model.close_from_app(&origin, previous, wall_ms()) {
                Ok(closed) => closed.into_iter().collect(),
                Err(error) => {
                    return failure(&self.connection, message, "AccessDenied", &error).await;
                }
            }
        } else {
            Vec::new()
        };
        if expects_reply(message) {
            write(self.connection.reply(&message.header(), &())).await?;
        }
        close_signals(&self.connection, closed).await
    }

    async fn refresh_prompts(&mut self) -> Result<(), String> {
        if let Some(compositor) = &self.compositor
            && let Ok(response) = compositor.request(&["deferreddialogs"]).await
            && let Ok(dialogs) = serde_json::from_str(&response)
        {
            close_signals(
                &self.connection,
                self.prompts
                    .sync(&mut self.model, dialogs, Instant::now(), wall_ms())?,
            )
            .await?;
        }
        Ok(())
    }

    async fn method(
        &mut self,
        message: Message,
        events: &mpsc::Sender<Event>,
    ) -> Result<(), String> {
        let header = message.header();
        let Some(sender) = header.sender().map(zbus::names::UniqueName::as_str) else {
            return Ok(());
        };
        if !self.sender_gate.accepts(sender, Instant::now()) {
            return failure(
                &self.connection,
                &message,
                "LimitsExceeded",
                tr("shell-notification-method-rate-exceeded"),
            )
            .await;
        }
        if header.path().map(zbus::zvariant::ObjectPath::as_str) != Some(PATH) {
            return failure(
                &self.connection,
                &message,
                "UnknownObject",
                tr("shell-unknown-notification-object"),
            )
            .await;
        }
        let interface = header.interface().map(zbus::names::InterfaceName::as_str);
        let member = header.member().map_or("", zbus::names::MemberName::as_str);
        if interface == Some("org.freedesktop.DBus.Introspectable") && member == "Introspect" {
            if message.body().deserialize::<()>().is_err() {
                return failure(
                    &self.connection,
                    &message,
                    "InvalidArgs",
                    tr("shell-expected-no-arguments"),
                )
                .await;
            }
            if expects_reply(&message) {
                write(self.connection.reply(&header, &XML)).await?;
            }
            return Ok(());
        }
        if interface == Some(UPDATES) && member == "Confirm" {
            // Like the notification buttons, only open a prompt with no countdown.
            use crate::system_controls::Action;
            if expects_reply(&message) {
                let accepted = super::origin::settings_sender(&self.identity, sender).await
                    && message.body().deserialize::<bool>().is_ok_and(|restart| {
                        let action = if restart {
                            Action::Restart
                        } else {
                            Action::LogOut
                        };
                        events.try_send(Event::Confirm(action)).is_ok()
                    });
                write(self.connection.reply(&header, &accepted)).await?;
            }
            return Ok(());
        }
        if interface == Some(portal_notification::BRIDGE) {
            return self.portal_method(&message, sender, member).await;
        }
        if interface != Some(SERVICE) {
            return failure(
                &self.connection,
                &message,
                "UnknownInterface",
                tr("shell-unknown-notification-interface"),
            )
            .await;
        }
        match member {
            "GetCapabilities" => {
                if message.body().deserialize::<()>().is_err() {
                    return failure(
                        &self.connection,
                        &message,
                        "InvalidArgs",
                        tr("shell-expected-no-arguments"),
                    )
                    .await;
                }
                if expects_reply(&message) {
                    write(self.connection.reply(
                        &header,
                        &vec![
                            "body",
                            "body-images",
                            "icon-static",
                            "actions",
                            "inline-reply",
                        ],
                    ))
                    .await?;
                }
            }
            "GetServerInformation" => {
                if message.body().deserialize::<()>().is_err() {
                    return failure(
                        &self.connection,
                        &message,
                        "InvalidArgs",
                        tr("shell-expected-no-arguments"),
                    )
                    .await;
                }
                if expects_reply(&message) {
                    write(self.connection.reply(
                        &header,
                        &("enzUI", "enzimos", env!("CARGO_PKG_VERSION"), "1.3"),
                    ))
                    .await?;
                }
            }
            "Notify" => {
                let (draft, quiet) = match message
                    .body()
                    .deserialize::<Arguments>()
                    .map_err(|_| tr("shell-invalid-notification-arguments").to_owned())
                    .and_then(|args| {
                        let quiet = args.6.get("x-enzimos-no-banner")
                            .and_then(|value| bool::try_from(value).ok()).unwrap_or(false);
                        Draft::parse(args).map(|draft| (draft, quiet))
                    })
                {
                    Ok(draft) => draft,
                    Err(error) => {
                        return failure(&self.connection, &message, "InvalidArgs", &error).await;
                    }
                };
                let origin = match Origin::capture(
                    &self.identity,
                    sender,
                    self.target.unit(),
                    &self.root,
                    draft.desktop_entry.as_deref().unwrap_or(&draft.app_name),
                    &draft.requested_icon,
                )
                .await
                {
                    Ok(origin) => origin,
                    Err(error) => {
                        return failure(&self.connection, &message, "AccessDenied", &error).await;
                    }
                };
                if !self.app_gate.accepts(&origin.principal, Instant::now()) {
                    return failure(
                        &self.connection,
                        &message,
                        "LimitsExceeded",
                        tr("shell-application-notification-rate-exceeded"),
                    )
                    .await;
                }
                let result = if quiet {
                    self.model.post_with_banner(origin, draft, Instant::now(), wall_ms(), false)
                } else {
                    self.post(origin, draft).await
                };
                let posted = match result {
                    Ok(posted) => posted,
                    Err(error) => {
                        return failure(&self.connection, &message, "AccessDenied", &error).await;
                    }
                };
                if expects_reply(&message) {
                    write(self.connection.reply(&header, &posted.id)).await?;
                }
                close_signals(&self.connection, posted.closed).await?;
            }
            "CloseNotification" => {
                let Ok(id) = message.body().deserialize::<u32>() else {
                    return failure(
                        &self.connection,
                        &message,
                        "InvalidArgs",
                        tr("shell-invalid-notification-identity"),
                    )
                    .await;
                };
                let origin = match Origin::capture(
                    &self.identity,
                    sender,
                    self.target.unit(),
                    &self.root,
                    "",
                    "",
                )
                .await
                {
                    Ok(origin) => origin,
                    Err(error) => {
                        return failure(&self.connection, &message, "AccessDenied", &error).await;
                    }
                };
                let closed = match self.model.close_from_app(&origin, id, wall_ms()) {
                    Ok(closed) => closed,
                    Err(error) => {
                        return failure(&self.connection, &message, "AccessDenied", &error).await;
                    }
                };
                if expects_reply(&message) {
                    write(self.connection.reply(&header, &())).await?;
                }
                close_signals(&self.connection, closed.into_iter().collect()).await?;
            }
            _ => {
                return failure(
                    &self.connection,
                    &message,
                    "UnknownMethod",
                    tr("shell-unknown-notification-method"),
                )
                .await;
            }
        }
        Ok(())
    }
    async fn alarm(
        &mut self,
        notice: crate::alarms::Notice,
        clock_24h: bool,
    ) -> Result<(), String> {
        use crate::alarms::Notice;
        let (card, ringing) = match notice {
            Notice::Stop(source) => {
                let closed = self
                    .alarms
                    .remove(&source)
                    .and_then(|id| self.model.withdraw(id, wall_ms()));
                return close_signals(&self.connection, closed.into_iter().collect()).await;
            }
            Notice::Ring(card) => (card, true),
            Notice::Missed(card) => (card, false),
            Notice::Timer(_) => return Ok(()),
        };
        let mut origin = Origin::internal("alarm-clock")?;
        origin.label = tr("shell-alarm-clock").into();
        origin.app_icon = crate::icon_theme::lookup(crate::alarms::CLIENT, 48);
        let mut draft = alarm_draft(&card, ringing, clock_24h);
        if ringing {
            draft.replaces = self.alarms.get(&card.source).copied().unwrap_or_default();
        }
        let posted = self.post(origin, draft).await?;
        if ringing {
            self.alarms.insert(card.source, posted.id);
        }
        close_signals(&self.connection, posted.closed).await
    }

    /// Closing the card of a ringing alarm in any way dismisses it.
    fn dismiss_closed_alarms(&mut self) {
        let model = &self.model;
        self.alarms.retain(|source, id| {
            let open = model.is_active(*id);
            if !open {
                crate::alarms::answer(*source, crate::alarms::Answer::Dismiss);
            }
            open
        });
    }

    async fn post_memory(&mut self, notice: super::memory::Notice) -> Result<(), String> {
        let active = self.active_notice(MANAGER);
        if !notice.quiet || active.is_some() {
            let mut origin = Origin::internal("activity")?;
            origin.app_icon = notice.icon;
            let mut draft = system_draft();
            draft.replaces = if notice.quiet {
                active.unwrap_or_default()
            } else {
                0
            };
            draft.summary = notice.summary;
            draft.body = notice.body;
            draft.suppress_sound = notice.quiet;
            draft
                .actions
                .push(button("default", "shell-memory-open-task-manager"));
            if notice.reopen.is_some() {
                draft.actions.push(button(REOPEN, "shell-memory-reopen"));
            }
            draft
                .actions
                .push(button(MANAGER, "shell-memory-open-task-manager"));
            if !notice.quiet && active.is_some() {
                self.replace_notice(MANAGER, "activity", None).await?;
            }
            let posted = self.post(origin, draft).await?;
            self.reopen = notice.reopen;
            close_signals(&self.connection, posted.closed).await?;
        }
        Ok(())
    }

    async fn command(
        &mut self,
        command: Command,
        events: &mpsc::Sender<Event>,
    ) -> Result<(), String> {
        match command {
            Command::PostCapture(capture) => {
                let posted = match Origin::internal(capture.icon()) {
                    Ok(origin) => self.post(origin, capture.into_draft()).await,
                    Err(error) => Err(error),
                };
                let result = match posted {
                    Ok(posted) => close_signals(&self.connection, posted.closed).await,
                    Err(error) => Err(error),
                };
                events
                    .try_send(Event::PostedCapture(result))
                    .map_err(|_| "Notification consumer is unavailable or busy")?;
            }
            Command::Backup(notice, ack) => {
                let draft =
                    notice.map(|notice| settings_draft(BACKUPS, notice.summary, notice.body));
                let result = self.replace_notice(BACKUPS, "shield-alert", draft).await;
                let _ = ack.try_send(result);
            }
            Command::ServerBackup(notice, ack) => {
                let draft =
                    notice.map(|notice| settings_draft(SERVERS, notice.summary, notice.body));
                let result = self.replace_notice(SERVERS, "server", draft).await;
                let _ = ack.try_send(result);
            }
            Command::Memory(notice) => {
                let result = self.post_memory(notice).await;
                events
                    .try_send(Event::PostedMaintenance(result))
                    .map_err(|_| "Notification consumer is unavailable or busy")?;
            }
            Command::LowStorage(low) => {
                let draft = low.then(|| {
                    settings_draft(
                        STORAGE,
                        tr("shell-storage-low-title").into(),
                        tr("shell-storage-low-body").into(),
                    )
                });
                let result = self.replace_notice(STORAGE, "hard-drive", draft).await;
                events
                    .try_send(Event::PostedMaintenance(result))
                    .map_err(|_| "Notification consumer is unavailable or busy")?;
            }
            Command::TemporarySettings(reason) => {
                use super::maintenance::TemporarySettings;
                let mut draft = system_draft();
                let icon = match reason {
                    TemporarySettings::DiskFull => {
                        draft.summary = tr("shell-disk-full-title").into();
                        draft.body = tr("shell-disk-full-temporary-settings").into();
                        draft.actions = vec![
                            button("default", "shell-open-files"),
                            button(FILES, "shell-open-files"),
                        ];
                        "hard-drive"
                    }
                    TemporarySettings::Unusable => {
                        draft.body = tr("shell-default-settings-unusable").into();
                        "settings"
                    }
                    TemporarySettings::Crashes => {
                        draft.body = tr("shell-default-settings-crashes").into();
                        "settings"
                    }
                };
                let result = self.replace_notice(FILES, icon, Some(draft)).await;
                events
                    .try_send(Event::PostedMaintenance(result))
                    .map_err(|_| "Notification consumer is unavailable or busy")?;
            }
            Command::UpdateStatus(status) => {
                if status.is_some() && self.update_status == status {
                    return Ok(());
                }
                use super::maintenance::Update;
                let previous = match self.update_status {
                    Some(Update::Restart { .. } | Update::RepairRestart { .. }) => UPDATE_RESTART,
                    Some(Update::Damaged(_) | Update::Incomplete(_)) => REVIEW_REPAIR,
                    Some(
                        Update::ChangesMissing { .. }
                        | Update::Attention
                        | Update::Failed(_)
                        | Update::Available { .. },
                    ) => UPDATE_ATTENTION,
                    None => match status {
                        Some(Update::Available { .. }) => UPDATE_ATTENTION,
                        _ => LOG_OUT,
                    },
                };
                let draft = status.clone().map(|change| match change {
                    Update::Restart { system_copy } => restart_draft(system_copy),
                    Update::RepairRestart { system_copy } => {
                        let mut draft = restart_draft(system_copy);
                        draft.summary = tr("shell-runtime-restart").into();
                        draft
                    }
                    Update::Damaged(damage) => {
                        repair_draft(tr("shell-runtime-damaged"), damage.detail())
                    }
                    Update::Incomplete(damage) => repair_draft(
                        tr("shell-runtime-incomplete"),
                        damage.map_or_else(|| tr("shell-runtime-retry"), |d| d.detail()),
                    ),
                    Update::ChangesMissing { folders } => settings_draft(
                        UPDATE_ATTENTION,
                        tr("shell-live-changes-missing-title").into(),
                        tr(if folders {
                            "shell-review-update"
                        } else {
                            "shell-live-changes-missing-detail"
                        })
                        .into(),
                    ),
                    Update::Failed(reason) => settings_draft(
                        UPDATE_ATTENTION,
                        tr("shell-live-failed-title").into(),
                        reason,
                    ),
                    Update::Attention => settings_draft(
                        UPDATE_ATTENTION,
                        tr("shell-live-interrupted-title").into(),
                        tr("shell-review-update").into(),
                    ),
                    Update::Available { count, removals } => {
                        let (title, body) = if count > 0 {
                            let body = if removals > 0 {
                                format!(
                                    "{} · {}",
                                    crate::tr!("shell-live-removals", "count" => removals),
                                    tr("shell-review-update")
                                )
                            } else {
                                tr("shell-review-update").into()
                            };
                            (
                                crate::tr!("shell-live-available-title", "count" => count),
                                body,
                            )
                        } else {
                            (
                                crate::tr!("shell-live-removals", "count" => removals),
                                tr("shell-review-update").into(),
                            )
                        };
                        settings_draft(UPDATE_ATTENTION, title, body)
                    }
                });
                let result = self.replace_notice(previous, "download", draft).await;
                if result.is_ok() {
                    self.update_status = status;
                }
                events
                    .try_send(Event::PostedMaintenance(result))
                    .map_err(|_| "Notification consumer is unavailable or busy")?;
            }
            Command::PostDesktopUpdate => {
                if !matches!(
                    self.update_status,
                    None | Some(super::maintenance::Update::Available { .. })
                ) {
                    return Ok(());
                }
                let result = self
                    .replace_notice(LOG_OUT, "download", Some(update_draft(false)))
                    .await;
                events
                    .try_send(Event::PostedMaintenance(result))
                    .map_err(|_| "Notification consumer is unavailable or busy")?;
            }
            Command::PostAiComponent(component) => {
                let posted = match Origin::internal("sparkles") {
                    Ok(origin) => self.post(origin, ai_component_draft(&component)).await,
                    Err(error) => Err(error),
                };
                let result = match posted {
                    Ok(posted) => close_signals(&self.connection, posted.closed).await,
                    Err(error) => Err(error),
                };
                events
                    .try_send(Event::PostedAiComponent(result))
                    .map_err(|_| "Notification consumer is unavailable or busy")?;
            }
            Command::Alarm(notice, clock_24h) => self.alarm(notice, clock_24h).await?,
            Command::PostMesh(notice) => {
                let posted = match Origin::internal("network") {
                    Ok(origin) => self.post(origin, mesh_draft(&notice)).await,
                    Err(error) => Err(error),
                };
                let result = match posted {
                    Ok(posted) => close_signals(&self.connection, posted.closed).await,
                    Err(error) => Err(error),
                };
                events
                    .try_send(Event::PostedMesh(result))
                    .map_err(|_| "Notification consumer is unavailable or busy")?;
            }
            Command::PostDrivers(notice) => {
                let posted = match Origin::internal("cpu") {
                    Ok(origin) => self.post(origin, drivers_draft(&notice)).await,
                    Err(error) => Err(error),
                };
                let result = match posted {
                    Ok(posted) => close_signals(&self.connection, posted.closed).await,
                    Err(error) => Err(error),
                };
                events
                    .try_send(Event::PostedDrivers(result))
                    .map_err(|_| "Notification consumer is unavailable or busy")?;
            }
            Command::SetupWork(work) => {
                // Once dismissed, the notice stays away until setup ends.
                let active = self.setup_notice.filter(|id| self.model.is_active(*id));
                if self.setup_notice.is_some() && active.is_none() {
                    return Ok(());
                }
                if work.is_none() && active.is_none() {
                    return Ok(());
                }
                self.setup_recovery |=
                    work.is_some_and(crate::system_settings::SetupWork::is_recovery);
                let mut draft = setup_work_draft(work, self.setup_recovery);
                // Steps update the notice in place; the finished notice is new
                // news, so it replaces the progress without taking its age or
                // leaving it in history.
                let mut closed = Vec::new();
                match (work, active) {
                    (Some(_), Some(id)) => draft.replaces = id,
                    (None, Some(id)) => closed.extend(self.model.withdraw(id, wall_ms())),
                    _ => {}
                }
                if work.is_none() && !self.setup_recovery {
                    return close_signals(&self.connection, closed).await;
                }
                let posted = match Origin::internal("settings") {
                    Ok(origin) => self.post(origin, draft).await,
                    Err(error) => Err(error),
                };
                let result = match posted {
                    Ok(posted) => {
                        self.setup_notice = Some(posted.id);
                        closed.extend(posted.closed);
                        close_signals(&self.connection, closed).await
                    }
                    Err(error) => Err(error),
                };
                events
                    .try_send(Event::PostedSetupWork(result))
                    .map_err(|_| "Notification consumer is unavailable or busy")?;
            }
            Command::Action { key, action, token } => {
                let result = match self.model.authorize(key, action) {
                    Err(error) => Err(error),
                    Ok(dispatch) if dispatch.origin.is_internal() => {
                        let result = if matches!(&dispatch.action, Action::Invoke(action) if action == LATER)
                        {
                            Ok(())
                        } else if let Action::Invoke(action) = &dispatch.action
                            && let Some(answer) = alarm_answer(action)
                            && let Some(source) = self
                                .alarms
                                .iter()
                                .find_map(|(source, id)| (*id == key.id).then_some(*source))
                        {
                            self.alarms.remove(&source);
                            crate::alarms::answer(source, answer);
                            Ok(())
                        } else if let Action::Invoke(action) = &dispatch.action
                            && action == REOPEN
                            && let Some(target) = self.reopen.clone()
                        {
                            events
                                .try_send(Event::Launch(target))
                                .map_err(|_| "Notification consumer is unavailable or busy".into())
                        } else if let Action::Invoke(action) = &dispatch.action
                            && let Some(event) = self
                                .model
                                .get(key)
                                .and_then(|entry| system_action(&entry.draft, action))
                        {
                            events
                                .try_send(event)
                                .map_err(|_| "Notification consumer is unavailable or busy".into())
                        } else if let Some(id) = self.prompts.id_for(key)
                            && matches!(&dispatch.action, Action::Invoke(action) if action == prompts::SHOW)
                            && let Some(compositor) = &self.compositor
                        {
                            prompts::reveal(compositor, id).await
                        } else if let Some(file) = self
                            .model
                            .get(key)
                            .and_then(|entry| entry.draft.saved_file.clone())
                        {
                            match &dispatch.action {
                                Action::Invoke(action) if action == capture::COPY => {
                                    file.copy(crate::capture::clipboard_tool(
                                        &crate::system_controls::SystemControls::from_environment(),
                                    ))
                                    .await
                                }
                                Action::Invoke(action) if action == capture::DELETE => {
                                    match file.trash().await {
                                        // The Undo notice takes this one's place.
                                        Ok(trashed) => {
                                            let undo = self.model.get(key).map(|entry| {
                                                CaptureNotice::trashed(
                                                    trashed,
                                                    &entry.draft,
                                                    key.id,
                                                )
                                            });
                                            return self
                                                .replace_capture_notice(key, undo, events)
                                                .await;
                                        }
                                        Err(error) => Err(error),
                                    }
                                }
                                Action::Invoke(action) if action == capture::UNDO => {
                                    match file.restore(key.id).await {
                                        Ok(Some(original)) => {
                                            return self
                                                .replace_capture_notice(key, Some(original), events)
                                                .await;
                                        }
                                        Ok(None) => Ok(()),
                                        Err(error) => Err(error),
                                    }
                                }
                                action => {
                                    let folder = matches!(action, Action::Invoke(action) if action == capture::SHOW);
                                    let opened = file.open(token.as_deref(), folder).await;
                                    if opened.is_ok() {
                                        events.try_send(Event::OpenedCapture).map_err(
                                            |_| "Notification consumer is unavailable or busy",
                                        )?;
                                    }
                                    opened
                                }
                            }
                        } else {
                            Err(tr("shell-notification-action-is-unavailable-or-invalid").into())
                        };
                        if result.is_ok() {
                            let closed = self.model.action_delivered(key, wall_ms());
                            close_signals(&self.connection, closed.into_iter().collect()).await?;
                        }
                        result
                    }
                    Ok(dispatch) if self.portal_notifications.contains_key(&dispatch.id) => {
                        let delivery = &self.portal_notifications[&dispatch.id];
                        let result = match &dispatch.action {
                            Action::Invoke(action) => tokio::time::timeout(
                                Duration::from_secs(2),
                                portal_notification::dispatch(
                                    &self.connection,
                                    &dispatch.origin.sender,
                                    delivery,
                                    action,
                                    token.as_deref(),
                                ),
                            )
                            .await
                            .map_err(|_| "Portal notification action timed out".to_owned())
                            .and_then(|result| result.map_err(|error| error.to_string())),
                            Action::Reply(_) => {
                                Err("Portal notification does not accept inline replies".into())
                            }
                        };
                        if result.is_ok() {
                            self.model.action_delivered(key, wall_ms());
                        }
                        result
                    }
                    Ok(dispatch) => match dispatch
                        .origin
                        .verify(&self.identity, self.target.unit())
                        .await
                    {
                        Err(error) => {
                            match reopening(&self.identity, &self.root, &dispatch).await {
                                Some((origin, target)) => {
                                    events
                                        .try_send(Event::Reopen {
                                            key,
                                            origin: Box::new(origin),
                                            target,
                                            token,
                                        })
                                        .map_err(
                                            |_| "Notification consumer is unavailable or busy",
                                        )?;
                                    return Ok(());
                                }
                                None => Err(error),
                            }
                        }
                        Ok(()) => match self.model.authorize(key, dispatch.action.clone()) {
                            Err(error) => Err(error),
                            Ok(dispatch) => {
                                match &dispatch.action {
                                    Action::Invoke(action) => {
                                        // The specification sends the token just before the action.
                                        if let Some(token) = token
                                            .as_deref()
                                            .filter(|t| !t.is_empty() && t.len() <= 4096)
                                        {
                                            write(self.connection.emit_signal(
                                                Some(dispatch.origin.sender.as_str()),
                                                PATH,
                                                SERVICE,
                                                "ActivationToken",
                                                &(dispatch.id, token),
                                            ))
                                            .await?;
                                        }
                                        write(self.connection.emit_signal(
                                            Some(dispatch.origin.sender.as_str()),
                                            PATH,
                                            SERVICE,
                                            "ActionInvoked",
                                            &(dispatch.id, action),
                                        ))
                                        .await?;
                                    }
                                    Action::Reply(text) => {
                                        write(self.connection.emit_signal(
                                            Some(dispatch.origin.sender.as_str()),
                                            PATH,
                                            SERVICE,
                                            "NotificationReplied",
                                            &(dispatch.id, text),
                                        ))
                                        .await?;
                                    }
                                }
                                let closed = self.model.action_delivered(key, wall_ms());
                                close_signals(&self.connection, closed.into_iter().collect())
                                    .await?;
                                Ok(())
                            }
                        },
                    },
                };
                events
                    .try_send(Event::Action { key, result })
                    .map_err(|_| "Notification consumer is unavailable or busy")?;
            }
            Command::Dismiss(key) => {
                let closed = self.model.dismiss(key, wall_ms());
                close_signals(&self.connection, closed.into_iter().collect()).await?;
            }
            Command::Later(key, until_ms) => {
                let desktop = self.model.get(key).and_then(|entry| {
                    match self.portal_notifications.get(&key.id) {
                        Some(delivery) => crate::default_apps::entry_path(&delivery.app_id),
                        None => own_app_entry(&entry.origin.label),
                    }
                });
                self.model.postpone(key, until_ms, wall_ms(), desktop);
            }
            Command::Read(keys) => {
                for key in keys.into_iter().take(64) {
                    self.model.mark_read(key);
                }
            }
            Command::HoldToasts(keys) => self.model.hold_toasts(&keys, Instant::now()),
            Command::Policy(policy) => {
                let result = match self.model.set_policy(policy, wall_ms()) {
                    Ok(closed) => {
                        close_signals(&self.connection, closed).await?;
                        Ok(())
                    }
                    Err(error) => Err(error),
                };
                events
                    .try_send(Event::Policy(result))
                    .map_err(|_| "Notification consumer is unavailable or busy")?;
            }
            Command::ClearHistory => self.model.clear_history(),
        }
        Ok(())
    }
    fn publish(&mut self, snapshots: &watch::Sender<Arc<Snapshot>>, dropped: u64) {
        if self.model.take_dirty() || snapshots.borrow().dropped_frames != dropped {
            let mut active: Vec<_> = self.model.active().cloned().collect();
            self.portal_notifications
                .retain(|id, _| active.iter().any(|entry| entry.key.id == *id));
            active.sort_by_key(|notification| std::cmp::Reverse(notification.key.revision));
            snapshots.send_replace(Arc::new(Snapshot {
                epoch: self.epoch,
                policy: self.model.policy().clone(),
                active,
                history: self.model.history().iter().cloned().collect(),
                dropped_frames: dropped,
            }));
        }
    }
}
pub struct Initial {
    pub root: PathBuf,
    pub policy: Policy,
    pub history: Vec<Archived>,
    pub(crate) later: Vec<super::later::Entry>,
}
pub async fn run(
    root: PathBuf,
    policy: Policy,
    commands: mpsc::Receiver<Command>,
    snapshots: watch::Sender<Arc<Snapshot>>,
    events: mpsc::Sender<Event>,
) -> Result<(), String> {
    run_initialized(
        Initial {
            root,
            policy,
            history: Vec::new(),
            later: Vec::new(),
        },
        commands,
        snapshots,
        events,
    )
    .await
}
pub async fn run_initialized(
    initial: Initial,
    mut commands: mpsc::Receiver<Command>,
    snapshots: watch::Sender<Arc<Snapshot>>,
    events: mpsc::Sender<Event>,
) -> Result<(), String> {
    let Initial {
        root,
        policy,
        history,
        later,
    } = initial;
    if !root.is_absolute() {
        return Err(tr("shell-notification-source-root-must-be-explicit").into());
    }
    let epoch = snapshots.borrow().epoch;
    let mut model = Model::new(epoch, policy)?;
    model.restore_history(history, wall_ms())?;
    model.restore_later(later, Instant::now());
    let target = tokio::task::spawn_blocking(Target::from_environment)
        .await
        .map_err(|_| tr("shell-notification-scope-reader-stopped"))??;
    let dropped = Arc::new(AtomicU64::new(0));
    let connection = target.connect(std::sync::Arc::clone(&dropped)).await?;
    let identity = target.connect(std::sync::Arc::clone(&dropped)).await?;
    let rule = MatchRule::builder().msg_type(Type::MethodCall).build();
    let mut incoming = MessageStream::for_match_rule(rule, &connection, Some(8))
        .await
        .map_err(|_| tr("shell-cannot-register-notification-methods"))?;
    let ownership = tokio::time::timeout(
        Duration::from_secs(2),
        connection.request_name_with_flags(SERVICE, RequestNameFlags::DoNotQueue.into()),
    )
    .await
    .map_err(|_| tr("shell-notification-name-request-timed-out"))?
    .map_err(|_| tr("shell-another-notification-service-already-owns-this-bus"))?;
    if ownership != zbus::fdo::RequestNameReply::PrimaryOwner {
        return Err(match notification_owner(&connection).await {
            Some(program) => held_by(&program),
            None => tr("shell-notification-service-did-not-acquire-exclusive-ownership").into(),
        });
    }
    let mut service = Service {
        epoch,
        target,
        root,
        connection,
        identity,
        model,
        compositor: Compositor::from_environment().ok(),
        prompts: Prompts::default(),
        sender_gate: Gate::default(),
        app_gate: Gate::default(),
        portal_notifications: BTreeMap::new(),
        reopen: None,
        update_status: None,
        setup_notice: None,
        setup_recovery: false,
        alarms: BTreeMap::new(),
    };
    events
        .try_send(Event::Ready(epoch))
        .map_err(|_| tr("shell-notification-consumer-is-unavailable"))?;
    service.withdraw_access_reviews();
    service.publish(&snapshots, 0);
    // Expiry and toast motion tick every 250 ms while a notification shows;
    // with none, only history pruning remains, which a slow tick covers.
    let period = |service: &Service| {
        Duration::from_millis(if service.model.has_active() {
            250
        } else {
            5000
        })
    };
    let mut next = tokio::time::Instant::now() + period(&service);
    let access = access::updates();
    tokio::pin!(access);
    let mut ticked = false;
    let dialog_changes = crate::workspaces::deferred_dialog_changes(
        service
            .compositor
            .as_ref()
            .and_then(Compositor::event_socket),
    );
    tokio::pin!(dialog_changes);
    let result = loop {
        let result = tokio::select! {
            biased;
            () = snapshots.closed() => break Ok(()),
            () = service.connection.closed() => break Err(tr("shell-notification-bus-connection-closed").into()),
            () = service.identity.closed() => break Err(tr("shell-notification-identity-connection-closed").into()),
            () = tokio::time::sleep_until(next) => { ticked = true; service.bring_back_due().await; let closed = service.model.expire(Instant::now(), wall_ms()); close_signals(&service.connection, closed).await },
            Some(updates) = access.next() => service.access_notice(&updates).await,
            command = commands.recv() => match command { Some(command) => service.command(command, &events).await, None => break Ok(()) },
            Some(()) = dialog_changes.next() => service.refresh_prompts().await,
            message = incoming.next() => match message { Some(Ok(message)) => service.method(message, &events).await, _ => break Err(tr("shell-notification-method-stream-ended").into()) },
        };
        if let Err(error) = result {
            break Err(error);
        }
        service.dismiss_closed_alarms();
        service.publish(&snapshots, dropped.load(Ordering::Relaxed));
        let soon = tokio::time::Instant::now() + period(&service);
        next = if std::mem::take(&mut ticked) {
            soon
        } else {
            next.min(soon)
        };
    };
    drop(incoming);
    let _ = tokio::time::timeout(Duration::from_secs(1), service.connection.close()).await;
    let _ = tokio::time::timeout(Duration::from_secs(1), service.identity.close()).await;
    result
}

/// The program that holds the notifications name (another daemon such as
/// mako, dunst or a desktop's own shell), from its process name.
async fn notification_owner(connection: &zbus::Connection) -> Option<String> {
    let bus = zbus::fdo::DBusProxy::new(connection).await.ok()?;
    let name = zbus::names::BusName::try_from(SERVICE).ok()?;
    let pid = tokio::time::timeout(
        Duration::from_secs(1),
        bus.get_connection_unix_process_id(name),
    )
    .await
    .ok()?
    .ok()?;
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(comm.trim().to_owned()).filter(|program| !program.is_empty())
}

/// What the notification center says when `program` holds notifications.
fn held_by(program: &str) -> String {
    enzimos_shell::tr!("shell-notifications-are-handled-by-another-program", "arg0" => program.to_owned())
}

/// The desktop entry of one of the desktop's own apps, by its name.
fn own_app_entry(label: &str) -> Option<PathBuf> {
    crate::catalog::APPS
        .iter()
        .find(|app| app.name == label)
        .and_then(|app| crate::catalog::desktop_id(app.id))
        .and_then(crate::default_apps::entry_path)
}

/// The app to start for a click on a notification whose sender has left the bus. Other
/// buttons only mean something to the sender.
async fn reopening(
    connection: &Connection,
    root: &Path,
    dispatch: &Dispatch,
) -> Option<(Origin, activation::Target)> {
    if !matches!(&dispatch.action, Action::Invoke(action) if action == "default")
        || !dispatch.origin.has_left(connection).await
    {
        return None;
    }
    let mut origin = dispatch.origin.clone();
    origin.leave();
    if origin.desktop.is_none() {
        origin.desktop = own_app_entry(&origin.label);
    }
    let target = activation::target(root, &origin).ok().flatten()?;
    Some((origin, target))
}

const MANAGER: &str = "open-task-manager";
const REOPEN: &str = "reopen-app";

fn system_action(draft: &Draft, key: &str) -> Option<Event> {
    use crate::system_controls::Action;
    if let Some(event) = access::action(draft, key) {
        return Some(event);
    }
    match key {
        MANAGER | "default" if draft.permits_action(MANAGER) => {
            Some(Event::Launch(super::memory::manager()))
        }
        FILES | "default" if draft.permits_action(FILES) => Some(Event::Launch(
            crate::search::AppTarget::Prepared("enzim-files".into()),
        )),
        REVIEW_REPAIR | "default" if draft.permits_action(REVIEW_REPAIR) => {
            Some(Event::ReviewRepair)
        }
        LOG_OUT => Some(Event::Confirm(Action::LogOut)),
        RESTART | UPDATE_RESTART => Some(Event::Confirm(Action::Restart)),
        "default" if draft.permits_action(LOG_OUT) || draft.permits_action(UPDATE_RESTART) => {
            Some(Event::Settings("updates"))
        }
        _ => [
            (UPDATE_ATTENTION, "updates"),
            (BACKUPS, "backups"),
            (SERVERS, "servers"),
            (STORAGE, "backups/space"),
            (OPEN_AI_COMPONENTS, "ai/gpu"),
            (OPEN_DRIVERS, crate::hardware_drivers::SETTINGS_ROUTE),
            (OPEN_MESH, crate::mesh::SETTINGS_ROUTE),
        ]
        .into_iter()
        .find(|(id, _)| key == *id || key == "default" && draft.permits_action(id))
        .map(|(_, route)| Event::Settings(route)),
    }
}

fn button(key: &str, label: &'static str) -> super::payload::Action {
    super::payload::Action {
        key: key.into(),
        label: tr(label).into(),
    }
}

fn repair_draft(title: &str, detail: &str) -> Draft {
    let mut draft = system_draft();
    draft.summary = title.into();
    draft.body = detail.into();
    draft.actions = vec![
        button("default", "shell-runtime-review"),
        button(REVIEW_REPAIR, "shell-runtime-review"),
    ];
    draft
}

fn settings_draft(key: &str, summary: String, body: String) -> Draft {
    let mut draft = system_draft();
    draft.summary = summary;
    draft.body = body;
    draft.actions = vec![
        button("default", "shell-open-settings"),
        button(key, "shell-open-settings"),
    ];
    draft
}

fn restart_draft(system_copy: bool) -> Draft {
    let mut draft = update_draft(true);
    draft.body = crate::system_settings::live_updates::restart_detail(system_copy).into();
    draft
}

pub(super) fn update_draft(restart: bool) -> Draft {
    let mut draft = system_draft();
    draft.summary = tr(if restart {
        "shell-live-restart-title"
    } else {
        "shell-desktop-updated"
    })
    .into();
    draft.body = tr(if restart {
        "shell-live-restart-detail"
    } else {
        "shell-all-applications-will-close-save-your-work-before-continuing"
    })
    .into();
    draft.actions = vec![
        button("default", "shell-open-settings"),
        if restart {
            button(UPDATE_RESTART, "shell-restart-now")
        } else {
            button(LOG_OUT, "shell-log-out-2")
        },
        button(LATER, "shell-later"),
    ];
    draft
}

fn system_draft() -> Draft {
    Draft {
        app_name: "enzimOS".into(),
        requested_icon: String::new(),
        desktop_entry: None,
        replaces: 0,
        summary: String::new(),
        body: String::new(),
        actions: Vec::new(),
        reply: None,
        image: None,
        urgency: Urgency::Normal,
        resident: false,
        suppress_sound: false,
        transient: false,
        timeout_ms: -1,
        value: None,
        on_call: false,
        saved_file: None,
        ringing: false,
    }
}

fn alarm_answer(key: &str) -> Option<crate::alarms::Answer> {
    use crate::alarms::Answer;
    match key {
        ALARM_SNOOZE => Some(Answer::Snooze),
        ALARM_DISMISS => Some(Answer::Dismiss),
        ALARM_OFF => Some(Answer::TurnOff),
        _ => None,
    }
}

fn alarm_draft(card: &crate::alarms::Card, ringing: bool, clock_24h: bool) -> Draft {
    use chrono::TimeZone;
    let timer = card.source == crate::alarms::Source::Timer;
    let mut draft = system_draft();
    draft.suppress_sound = true;
    let time = chrono::Local
        .timestamp_millis_opt(card.at)
        .single()
        .map(|at| {
            if ringing {
                crate::i18n::time(&at, clock_24h)
            } else {
                crate::i18n::local_timestamp(at, clock_24h)
            }
        })
        .unwrap_or_default();
    let label = card.title();
    if !ringing {
        draft.summary = tr(if timer {
            "shell-alarm-timer-missed"
        } else {
            "shell-alarm-missed"
        })
        .into();
        draft.body = if timer || card.label.is_empty() {
            time
        } else {
            format!("{label}\n{time}")
        };
        return draft;
    }
    draft.summary = label;
    draft.body = time;
    if card.muted {
        draft.body = format!("{}\n{}", draft.body, tr("shell-alarm-muted"));
    }
    draft.ringing = true;
    draft.transient = true;
    draft.timeout_ms = 0;
    if !timer {
        draft
            .actions
            .push(button(ALARM_SNOOZE, "shell-alarm-snooze"));
    }
    draft
        .actions
        .push(button(ALARM_DISMISS, "shell-alarm-dismiss"));
    if card.repeats {
        draft.actions.push(button(ALARM_OFF, "shell-alarm-off"));
    }
    draft
}

// `recovery` says whether a recovery step was shown, which the finished notice confirms.
fn setup_work_draft(work: Option<crate::system_settings::SetupWork>, recovery: bool) -> Draft {
    use crate::system_settings::SetupWork;

    let mut draft = system_draft();
    draft.suppress_sound = true;
    let (summary, body) = match work {
        Some(SetupWork::RecoveryImage) => (
            "shell-recovery-image-is-being-prepared",
            Some("shell-updates-wait-until-it-is-ready"),
        ),
        Some(SetupWork::RecoveryEnvironment) => (
            "shell-recovery-environment-is-being-published",
            Some("shell-updates-wait-until-it-is-ready"),
        ),
        Some(SetupWork::Acceleration) => {
            ("shell-setup-acceleration", Some("shell-live-keep-working"))
        }
        None => {
            draft.transient = true;
            draft.timeout_ms = 5000;
            (
                "shell-setup-finished",
                recovery.then_some("shell-setup-finished-detail"),
            )
        }
    };
    draft.summary = tr(summary).into();
    draft.body = body.map(tr).unwrap_or_default().into();
    draft.resident = work.is_some();
    draft
}

fn ai_component_draft(component: &crate::ai_components::Component) -> Draft {
    let mut draft = settings_draft(
        OPEN_AI_COMPONENTS,
        crate::tr!("ai-component-notice", "unit" => component.title().to_owned()),
        component.available_detail(),
    );
    draft.suppress_sound = true;
    draft
}

fn mesh_draft(notice: &crate::mesh::Notice) -> Draft {
    use crate::mesh::{Notice, title};
    let (summary, body) = match notice {
        Notice::SignIn(id) => (
            crate::tr!("shell-mesh-notice-sign-in", "name" => title(id)),
            crate::tr!("shell-mesh-notice-sign-in-detail", "name" => title(id)),
        ),
        Notice::Expiring(id, date) => (
            crate::tr!("shell-mesh-notice-expiring", "name" => title(id)),
            crate::tr!("shell-mesh-notice-expiring-detail", "name" => title(id), "date" => date.clone()),
        ),
    };
    settings_draft(OPEN_MESH, summary, body)
}

fn drivers_draft(notice: &crate::hardware_drivers::Notice) -> Draft {
    use crate::hardware_drivers::Notice;
    let mut draft = system_draft();
    let (summary, body) = match notice {
        Notice::Available(driver) => (
            tr("shell-drivers-notice"),
            crate::tr!("shell-drivers-notice-detail", "name" => driver.title().to_owned()),
        ),
        Notice::Restart(driver) => (
            tr("shell-drivers-restart-notice"),
            crate::tr!("shell-drivers-restart-notice-detail", "name" => driver.title().to_owned()),
        ),
    };
    draft.summary = summary.into();
    draft.body = body;
    let label = tr("shell-open-settings").to_owned();
    draft.actions = ["default", OPEN_DRIVERS]
        .into_iter()
        .map(|key| super::payload::Action {
            key: key.into(),
            label: label.clone(),
        })
        .collect();
    if matches!(notice, Notice::Restart(_)) {
        draft.actions.extend([
            button(RESTART, "shell-restart-now"),
            button(LATER, "shell-later"),
        ]);
    }
    draft.suppress_sound = true;
    draft
}

#[cfg(test)]
mod tests {
    #[test]
    fn runtime_repair_routes_without_settings() {
        let draft = repair_draft("", "");
        for action in ["default", REVIEW_REPAIR] {
            assert!(matches!(
                system_action(&draft, action),
                Some(Event::ReviewRepair)
            ));
        }
    }
    use super::*;
    use crate::system_settings::SetupWork;

    #[test]
    fn notification_bodies_never_end_the_session() {
        for (restart, key, expected) in [
            (
                true,
                UPDATE_RESTART,
                crate::system_controls::Action::Restart,
            ),
            (false, LOG_OUT, crate::system_controls::Action::LogOut),
        ] {
            let draft = update_draft(restart);
            assert!(
                draft.permits_action("default")
                    && draft.permits_action(key)
                    && draft.permits_action(LATER)
            );
            assert!(matches!(
                system_action(&draft, "default"),
                Some(Event::Settings("updates"))
            ));
            assert!(
                matches!(system_action(&draft, key), Some(Event::Confirm(action)) if action == expected)
            );
            assert!(system_action(&draft, LATER).is_none());
        }
        for (key, route) in [
            (BACKUPS, "backups"),
            (SERVERS, "servers"),
            (STORAGE, "backups/space"),
        ] {
            let draft = settings_draft(key, String::new(), String::new());
            for action in ["default", key] {
                assert!(
                    matches!(system_action(&draft, action), Some(Event::Settings(target)) if target == route)
                );
            }
        }
    }

    #[test]
    fn finished_setup_mentions_recovery_only_after_a_recovery_step() {
        assert!(setup_work_draft(Some(SetupWork::Acceleration), false).resident);
        let quiet = setup_work_draft(None, false);
        assert!(quiet.transient && !quiet.resident);
        assert!(quiet.body.is_empty());
        let recovered = setup_work_draft(None, true);
        assert_eq!(recovered.body, tr("shell-setup-finished-detail"));
    }

    #[tokio::test]
    async fn only_a_click_starts_the_app_of_a_sender_that_left() {
        let bus = crate::test_bus::Bus::start();
        let connection = bus.client().await;
        let root = tempfile::tempdir().unwrap();
        let entry = root.path().join("fixture.desktop");
        std::fs::write(&entry, "[Desktop Entry]\n").unwrap();
        let here = connection.unique_name().unwrap().to_string();
        for (sender, action, desktop, starts) in [
            (":1.999", "default", Some(&entry), true),
            (":1.999", "archive", Some(&entry), false),
            (":1.999", "default", None, false),
            (here.as_str(), "default", Some(&entry), false),
        ] {
            let mut origin = Origin::fixture("Fixture", 1);
            origin.sender = sender.into();
            origin.desktop = desktop.cloned();
            let dispatch = Dispatch {
                origin,
                id: 1,
                action: Action::Invoke(action.into()),
            };
            let found = reopening(&connection, root.path(), &dispatch).await;
            assert_eq!(found.is_some(), starts, "{sender} {action}");
            assert!(found.is_none_or(|(origin, _)| origin.is_gone()));
        }
    }
}
