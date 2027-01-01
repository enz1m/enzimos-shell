use crate::{Message as ShellMessage, Shell, plugin_panel};
use enzimos_shell::i18n::tr;
use enzimos_shell::plugins::view::Visual;
use enzimos_shell::{
    clipboard::{
        content::{Content, Kind},
        history::History,
        session::Target,
        transport::{self, Authority, Command, CommandSender, Event},
    },
    plugins::service::{Command as PluginCommand, Owner},
};
use enzui_widgets::file_icon::FileIconQuery;
use iced::{
    Subscription, Task,
    futures::{SinkExt, Stream},
};
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

/// How long after a failed connection the desktop's own history tries again.
const NATIVE_RETRY: Duration = Duration::from_secs(30);

struct Watcher {
    owner: Owner,
    authority: Arc<Authority>,
    collecting: bool,
    since: Instant,
}
#[derive(Default)]
pub(super) struct State {
    watchers: BTreeMap<String, Watcher>,
    history: History,
    target: Option<Target>,
    epoch: u64,
    channel: Option<CommandSender>,
    collection_sent: Option<bool>,
    error: Option<String>,
    pending: BTreeMap<u64, (Owner, u64)>,
    next_request: u64,
    phone: Option<crate::phone_clipboard::Handle>,
    phone_collecting: bool,
    phone_pending: Option<Arc<Content>>,
    phone_receipt: Option<(std::path::PathBuf, u64)>,
    phone_restoring: BTreeMap<u64, (std::path::PathBuf, u64)>,
    /// The desktop's own history needs the clipboard, to collect copies or to put one back.
    native: bool,
    /// Since when the desktop's own history collects copies.
    native_since: Option<Instant>,
    native_retry: Option<Instant>,
    native_request: Option<u64>,
}
impl State {
    fn unused(&self) -> bool {
        self.watchers.is_empty() && self.phone.is_none() && !self.native
    }
}
/// How the bar and panel draw copied content.
pub(super) fn visual(content: &Content) -> Option<Visual> {
    Some(match &content.kind {
        Kind::Text => Visual::Glyph("type"),
        Kind::Link => Visual::Glyph("link"),
        Kind::Image => Visual::Image(content.image.clone()?),
        Kind::Files {
            name,
            folder,
            count,
            ..
        } if *count == 1 => Visual::File(if *folder {
            FileIconQuery::directory()
        } else {
            FileIconQuery::file_name(name.clone())
        }),
        Kind::Files { count, folders, .. } => {
            Visual::Glyph(if folders == count { "folders" } else { "files" })
        }
    })
}
#[derive(Clone)]
pub(super) enum Message {
    Phone(crate::phone_clipboard::Notice),
    Connected(u64, CommandSender),
    Event(u64, Event),
    Unavailable(u64, String),
}
#[derive(Clone, Hash)]
struct Config {
    target: Target,
    epoch: u64,
}
fn stream(config: &Config) -> impl Stream<Item = Message> + use<> {
    let Config { target, epoch } = config.clone();
    iced::stream::channel(8, async move |mut output| {
        let (tx, commands, _stop) = match transport::channel(8) {
            Ok(channel) => channel,
            Err(reason) => {
                let _ = output.send(Message::Unavailable(epoch, reason)).await;
                std::future::pending::<()>().await;
                return;
            }
        };
        let (events, mut rx) = mpsc::channel(4);
        if output.send(Message::Connected(epoch, tx)).await.is_err() {
            return;
        }
        let mut worker =
            tokio::task::spawn_blocking(move || transport::run(target, commands, events));
        let reason = loop {
            tokio::select! {
                event = rx.recv() => match event {
                    Some(event) => if output.send(Message::Event(epoch, event)).await.is_err() { return; },
                    None => break match (&mut worker).await {
                        Ok(Err(reason)) => reason,
                        _ => tr("shell-clipboard-transport-stopped").into(),
                    },
                },
                result = &mut worker => break match result {
                    Ok(Err(reason)) => reason,
                    _ => tr("shell-clipboard-transport-stopped").into(),
                },
            }
        };
        let _ = output.send(Message::Unavailable(epoch, reason)).await;
        std::future::pending::<()>().await;
    })
}
fn message(value: Message) -> ShellMessage {
    ShellMessage::Plugin(plugin_panel::Message::Clipboard(value))
}
impl Shell {
    pub(super) fn clipboard_subscription(&self) -> Subscription<ShellMessage> {
        self.plugin
            .clipboard
            .target
            .clone()
            .map_or_else(Subscription::none, |target| {
                Subscription::run_with(
                    Config {
                        target,
                        epoch: self.plugin.clipboard.epoch,
                    },
                    stream,
                )
                .map(message)
            })
    }
    fn clipboard_provider(&mut self, owner: Owner, data: serde_json::Value) -> bool {
        if self.plugin.channel.as_ref().is_some_and(|channel| {
            channel
                .try_send(PluginCommand::Provider { owner, data })
                .is_ok()
        }) {
            true
        } else {
            self.plugin.error = Some(tr("shell-plugin-service-is-unavailable-or-busy").into());
            false
        }
    }
    fn clipboard_collect(&mut self) {
        let state = &mut self.plugin.clipboard;
        let collecting = (state.phone_collecting
            && state
                .phone
                .as_ref()
                .is_some_and(|phone| phone.authority.is_active()))
            || state.native_since.is_some()
            || state
                .watchers
                .values()
                .any(|w| w.collecting && w.authority.is_active());
        if state.collection_sent == Some(collecting) {
            return;
        }
        if let Some(channel) = &state.channel {
            if channel.try_send(Command::Collect(collecting)).is_ok() {
                state.collection_sent = Some(collecting);
            } else {
                let epoch = state.epoch;
                let _ = self.clipboard_message(Message::Unavailable(
                    epoch,
                    tr("shell-clipboard-control-channel-is-busy").into(),
                ));
            }
        }
    }
    pub(super) fn clipboard_subscribe(
        &mut self,
        owner: Owner,
        id: u64,
        enabled: bool,
        authority: Arc<Authority>,
    ) -> Task<ShellMessage> {
        let result = (|| {
            let state = &mut self.plugin.clipboard;
            if let Some(error) = &state.error {
                return Err(error.clone());
            }
            if state.target.is_none() {
                if !enabled {
                    return Ok(());
                }
                state.target = Some(Target::from_environment()?);
                state.epoch = state
                    .epoch
                    .checked_add(1)
                    .ok_or_else(|| tr("shell-clipboard-session-identities-exhausted"))?;
            }
            let watcher = state
                .watchers
                .entry(owner.id.clone())
                .or_insert_with(|| Watcher {
                    owner: owner.clone(),
                    authority,
                    collecting: false,
                    since: Instant::now(),
                });
            if watcher.owner != owner {
                return Err(tr("shell-clipboard-subscription-owner-changed").into());
            }
            if !watcher.collecting && enabled {
                watcher.since = Instant::now();
            }
            watcher.collecting = enabled;
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.clipboard_collect();
                if let Some(error) = self.plugin.clipboard.error.clone() {
                    self.plugin_reply(owner, id, false, &error);
                    return Task::none();
                }
                self.plugin_reply(owner.clone(), id, true, "");
                self.clipboard_provider(owner, serde_json::json!({"provider":"clipboard","event":"status","state":if enabled {"collecting"} else {"paused"}}));
            }
            Err(error) => self.plugin_reply(owner, id, false, &error),
        }
        Task::none()
    }
    pub(super) fn clipboard_restore(
        &mut self,
        owner: Owner,
        id: u64,
        blob: &str,
        gesture: &str,
        authority: Arc<Authority>,
    ) -> Task<ShellMessage> {
        let result = (|| {
            if !self.consume_plugin_gesture(&owner, gesture) {
                return Err(tr("shell-clipboard-restore-needs-a-current-user-action").into());
            }
            let state = &mut self.plugin.clipboard;
            if state.pending.len() >= 8 {
                return Err(tr("shell-clipboard-restore-is-busy").into());
            }
            let content = state
                .history
                .get(&owner, blob, Instant::now())
                .ok_or_else(|| tr("shell-clipboard-entry-is-no-longer-available"))?;
            let channel = state
                .channel
                .as_ref()
                .ok_or_else(|| tr("shell-clipboard-transport-is-unavailable"))?;
            state.next_request = state
                .next_request
                .checked_add(1)
                .ok_or_else(|| tr("shell-clipboard-request-identities-exhausted"))?;
            let request = state.next_request;
            channel
                .try_send(Command::Restore {
                    request,
                    content,
                    authority,
                })
                .map_err(|_| tr("shell-clipboard-restore-is-busy"))?;
            state.pending.insert(request, (owner.clone(), id));
            Ok::<_, String>(())
        })();
        if let Err(error) = result {
            self.plugin_reply(owner, id, false, &error);
        }
        Task::none()
    }
    pub(super) fn clipboard_release(
        &mut self,
        owner: Owner,
        id: u64,
        handles: &[String],
    ) -> Task<ShellMessage> {
        self.plugin.clipboard.history.release(&owner, handles);
        self.plugin_reply(owner, id, true, "");
        Task::none()
    }
    /// How the bar and panel draw `owner`'s history entry `handle`.
    pub(super) fn clipboard_visual(&self, owner: &Owner, handle: &str) -> Option<Visual> {
        let content = self
            .plugin
            .clipboard
            .history
            .get(owner, handle, Instant::now())?;
        visual(&content)
    }
    /// The bar's picture or file icon for an entry; text needs none beside the clipboard glyph.
    pub(super) fn clipboard_bar_visual(&self, owner: &Owner, handle: &str) -> Option<Visual> {
        let content = self
            .plugin
            .clipboard
            .history
            .get(owner, handle, Instant::now())?;
        matches!(content.kind, Kind::Image | Kind::Files { .. })
            .then(|| self.clipboard_visual(owner, handle))
            .flatten()
    }
    pub(super) fn clipboard_revoke(&mut self, owner: &Owner) {
        let state = &mut self.plugin.clipboard;
        if state
            .watchers
            .get(&owner.id)
            .is_some_and(|w| w.owner == *owner)
        {
            state.watchers.remove(&owner.id);
        }
        state.history.revoke(owner);
        state.pending.retain(|_, (expected, _)| expected != owner);
        if state.unused() {
            state.target = None;
            state.channel = None;
            state.collection_sent = None;
            state.error = None;
        }
        self.clipboard_collect();
    }
    pub(super) fn clipboard_clear(&mut self) {
        let epoch = self.plugin.clipboard.epoch;
        self.plugin.clipboard = State {
            epoch,
            ..Default::default()
        };
    }
    pub(super) fn clipboard_expire(&mut self) -> bool {
        let mut batches: Vec<(Owner, Vec<String>)> = Vec::new();
        let expired = self.plugin.clipboard.history.expire(Instant::now());
        let any = !expired.is_empty();
        for (owner, handle) in expired {
            if let Some((_, handles)) = batches.iter_mut().find(|(expected, _)| *expected == owner)
            {
                handles.push(handle);
            } else {
                batches.push((owner, vec![handle]));
            }
        }
        for (owner, handles) in batches {
            if self
                .plugin
                .live
                .get(&owner.id)
                .is_some_and(|live| live.owner == owner && live.authority.is_active())
            {
                for chunk in handles.chunks(128) {
                    self.clipboard_provider(
                        owner.clone(),
                        serde_json::json!({"provider":"clipboard","event":"removed","blobs":chunk}),
                    );
                }
            }
        }
        any
    }
    /// Gives the desktop's own history the clipboard while it is on or still holds entries.
    pub(super) fn clipboard_native_sync(&mut self) -> Task<ShellMessage> {
        let collect = self.clipboard.collects(self.desired_settings.clipboard);
        let native = enzimos_shell::desktop_session::mode().managed()
            && (collect || !self.clipboard.entries.is_empty());
        let now = Instant::now();
        let state = &mut self.plugin.clipboard;
        state.native = native;
        if !(native && collect) {
            state.native_since = None;
        } else if state.native_since.is_none() {
            state.native_since = Some(now);
        }
        if native
            && state.target.is_none()
            && state.native_retry.is_none_or(|at| at <= now)
            && let Some(epoch) = state.epoch.checked_add(1)
        {
            state.native_retry = Some(now + NATIVE_RETRY);
            if let Ok(target) = Target::from_environment() {
                state.epoch = epoch;
                state.target = Some(target);
                state.error = None;
            }
        } else if state.unused() {
            state.target = None;
            state.native_retry = None;
            state.channel = None;
            state.collection_sent = None;
        }
        self.clipboard_collect();
        Task::none()
    }
    /// Asks for `content` to go back on the clipboard; the request to expect in the answer.
    pub(super) fn clipboard_put_back(&mut self, content: Arc<Content>) -> Option<u64> {
        let authority = Arc::clone(&self.clipboard.authority);
        let state = &mut self.plugin.clipboard;
        let request = state.next_request.checked_add(1)?;
        state
            .channel
            .as_ref()?
            .try_send(Command::Restore {
                request,
                content,
                authority,
            })
            .ok()?;
        state.next_request = request;
        state.native_request = Some(request);
        Some(request)
    }
    fn phone_clipboard_restore(&mut self) {
        let state = &mut self.plugin.clipboard;
        let Some(phone) = state
            .phone
            .as_ref()
            .filter(|phone| phone.authority.is_active())
        else {
            state.phone_pending = None;
            return;
        };
        if let (Some(content), Some(channel)) = (&state.phone_pending, &state.channel) {
            let Some(request) = state.next_request.checked_add(1) else {
                return;
            };
            if channel
                .try_send(Command::Restore {
                    request,
                    content: Arc::clone(content),
                    authority: Arc::clone(&phone.authority),
                })
                .is_ok()
            {
                state.next_request = request;
                if let Some(receipt) = state.phone_receipt.take() {
                    state.phone_restoring.insert(request, receipt);
                }
                state.phone_pending = None;
            }
        }
    }
    fn phone_clipboard_notice(
        &mut self,
        notice: crate::phone_clipboard::Notice,
    ) -> Task<ShellMessage> {
        if notice
            .handle
            .as_ref()
            .is_some_and(|handle| !handle.authority.is_active())
        {
            return Task::none();
        }
        let state = &mut self.plugin.clipboard;
        state.phone = notice.handle;
        state.phone_collecting = notice.collecting;
        if state.phone.is_none() {
            state.phone_pending = None;
            if state.unused() {
                state.target = None;
                state.channel = None;
                state.collection_sent = None;
            }
        } else {
            if state.target.is_none()
                && let Ok(target) = Target::from_environment()
                && let Some(epoch) = state.epoch.checked_add(1)
            {
                state.epoch = epoch;
                state.target = Some(target);
                state.error = None;
            }
            if let Some(text) = notice.text {
                state.phone_receipt = notice.receipt;
                state.phone_pending = enzimos_shell::clipboard::content::Content::decode(
                    enzimos_shell::clipboard::content::Mime::Text,
                    text.into_bytes(),
                )
                .ok()
                .map(Arc::new);
            }
        }
        self.clipboard_collect();
        self.phone_clipboard_restore();
        Task::none()
    }
    pub(super) fn clipboard_message(&mut self, event: Message) -> Task<ShellMessage> {
        let event = match event {
            Message::Phone(notice) => return self.phone_clipboard_notice(notice),
            event => event,
        };
        let epoch = match &event {
            Message::Phone(_) => return Task::none(),
            Message::Connected(epoch, _)
            | Message::Event(epoch, _)
            | Message::Unavailable(epoch, _) => *epoch,
        };
        if epoch != self.plugin.clipboard.epoch || self.plugin.clipboard.target.is_none() {
            return Task::none();
        }
        match event {
            Message::Phone(_) => return Task::none(),
            Message::Connected(_, channel) => {
                self.plugin.clipboard.channel = Some(channel);
                self.plugin.clipboard.collection_sent = None;
                self.clipboard_collect();
                self.phone_clipboard_restore();
            }
            Message::Unavailable(_, error) => {
                let state = &mut self.plugin.clipboard;
                state.phone_restoring.clear();
                state.error = Some(error.clone());
                state.channel = None;
                state.target = None;
                state.collection_sent = None;
                state.history.clear();
                let pending = std::mem::take(&mut state.pending);
                let owners: Vec<_> = state.watchers.values().map(|w| w.owner.clone()).collect();
                for (_, (owner, id)) in pending {
                    self.plugin_reply(owner, id, false, &error);
                }
                for owner in owners {
                    self.clipboard_provider(owner, serde_json::json!({"provider":"clipboard","event":"unavailable","message":error}));
                }
                if let Some(request) = self.plugin.clipboard.native_request.take() {
                    return self.clipboard_restored(request, &Err(error));
                }
            }
            Message::Event(_, Event::Ready) => self.clipboard_collect(),
            Message::Event(_, Event::Restored { request, result }) => {
                if let Some((path, revision)) =
                    self.plugin.clipboard.phone_restoring.remove(&request)
                {
                    let accepted = result.is_ok();
                    return Task::future(async move {
                        let request = enzimos_phone_client::ControlRequest::ClipboardApplied {
                            revision,
                            accepted,
                        };
                        let _ = enzimos_phone_client::request(&path, &request).await;
                    })
                    .discard();
                }
                if let Some((owner, id)) = self.plugin.clipboard.pending.remove(&request) {
                    match result {
                        Ok(()) => self.plugin_reply(owner, id, true, ""),
                        Err(error) => self.plugin_reply(owner, id, false, &error),
                    }
                } else if self
                    .plugin
                    .clipboard
                    .native_request
                    .take_if(|native| *native == request)
                    .is_some()
                {
                    return self.clipboard_restored(request, &result);
                }
            }
            Message::Event(_, Event::Rejected { error, started }) => {
                if self.clipboard_native_since(started) {
                    self.clipboard_unrecorded(true);
                }
                let owners: Vec<_> = self
                    .plugin
                    .clipboard
                    .watchers
                    .values()
                    .filter(|w| w.collecting && w.since <= started && w.authority.is_active())
                    .map(|w| w.owner.clone())
                    .collect();
                for owner in owners {
                    self.clipboard_provider(
                        owner,
                        serde_json::json!({"provider":"clipboard","event":"error","message":error}),
                    );
                }
            }
            Message::Event(_, Event::Withheld { started }) => {
                if self.clipboard_native_since(started) {
                    self.clipboard_unrecorded(false);
                }
                let owners: Vec<_> = self
                    .plugin
                    .clipboard
                    .watchers
                    .values()
                    .filter(|w| w.collecting && w.since <= started && w.authority.is_active())
                    .map(|w| w.owner.clone())
                    .collect();
                for owner in owners {
                    self.clipboard_provider(
                        owner,
                        serde_json::json!({"provider":"clipboard","event":"withheld"}),
                    );
                }
            }
            Message::Event(_, Event::Copied { content, started }) => {
                if self.plugin.clipboard.phone_collecting
                    && matches!(content.mime, enzimos_shell::clipboard::content::Mime::Text)
                    && content.bytes.len() <= 48 * 1024
                    && let Some(phone) = self
                        .plugin
                        .clipboard
                        .phone
                        .as_ref()
                        .filter(|phone| phone.since <= started)
                    && let Ok(text) = std::str::from_utf8(&content.bytes)
                {
                    phone.publish(text.to_owned());
                }
                let native = if self.clipboard_native_since(started) {
                    self.clipboard_copied(Arc::clone(&content))
                } else {
                    Task::none()
                };
                self.clipboard_expire();
                let owners: Vec<_> = self
                    .plugin
                    .clipboard
                    .watchers
                    .values()
                    .filter(|w| w.collecting && w.since <= started && w.authority.is_active())
                    .map(|w| (w.owner.clone(), std::sync::Arc::clone(&w.authority)))
                    .collect();
                for (owner, authority) in owners {
                    match self.plugin.clipboard.history.insert(
                        owner.clone(),
                        authority,
                        std::sync::Arc::clone(&content),
                        Instant::now(),
                    ) {
                        Ok(published) => {
                            if !published.removed.is_empty() {
                                self.clipboard_provider(owner.clone(), serde_json::json!({"provider":"clipboard","event":"removed","blobs":published.removed}));
                            }
                            let handle = published.handle.clone();
                            if !self.clipboard_provider(owner.clone(), serde_json::json!({"provider":"clipboard","event":"entry","blob":published.handle,"preview":content.preview,"mime":content.mime.names()[0],"bytes":content.size(),"image":content.image.is_some(),"fresh":published.fresh})) && published.fresh {
                                self.plugin.clipboard.history.release(&owner, &[handle]);
                            }
                        }
                        Err(error) => {
                            self.clipboard_provider(owner, serde_json::json!({"provider":"clipboard","event":"error","message":error}));
                        }
                    }
                }
                return native;
            }
        }
        Task::none()
    }
    fn clipboard_native_since(&self, started: Instant) -> bool {
        self.plugin
            .clipboard
            .native_since
            .is_some_and(|since| since <= started)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use enzimos_shell::clipboard::content::Mime;
    use std::os::unix::fs::PermissionsExt;
    fn shell(root: &std::path::Path) -> (Shell, mpsc::Receiver<PluginCommand>) {
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let runtime = root.join("enzui-shell-platform/fixture");
        std::fs::create_dir_all(&runtime).unwrap();
        std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
        let compositor =
            enzimos_shell::compositor::Compositor::new("/usr/bin/true".into(), "fixture".into())
                .unwrap();
        let (mut shell, _) = Shell::new(compositor, "/".into());
        let (tx, rx) = mpsc::channel(32);
        shell.plugin.channel = Some(tx);
        shell.plugin.clipboard.target =
            Some(Target::managed(runtime, root.into(), "wayland-1".into()).unwrap());
        shell.plugin.clipboard.epoch = 1;
        (shell, rx)
    }
    fn owner(run: u64) -> Owner {
        Owner {
            id: "fixture".into(),
            activation: 1,
            run,
        }
    }
    fn content() -> Arc<Content> {
        Arc::new(Content::decode(Mime::Text, b"fixture".to_vec()).unwrap())
    }
    #[test]
    fn plugin_clipboard_behaviour() {
        {
            let root = tempfile::tempdir().unwrap();
            let (mut shell, _) = shell(root.path());
            let now = Instant::now();
            let authority = Arc::new(Authority::new(true));
            shell.plugin.clipboard.watchers.insert(
                "fixture".into(),
                Watcher {
                    owner: owner(2),
                    authority: std::sync::Arc::clone(&authority),
                    collecting: true,
                    since: now,
                },
            );
            let stored = shell
                .plugin
                .clipboard
                .history
                .insert(owner(2), authority, content(), now)
                .unwrap();
            let _ = shell.clipboard_message(Message::Unavailable(0, "stale".into()));
            shell.clipboard_revoke(&owner(1));
            assert!(
                shell
                    .plugin
                    .clipboard
                    .history
                    .get(&owner(2), &stored.handle, now)
                    .is_some()
            );
            assert!(shell.plugin.clipboard.target.is_some());
            shell.clipboard_revoke(&owner(2));
            assert!(
                shell
                    .plugin
                    .clipboard
                    .history
                    .get(&owner(2), &stored.handle, now)
                    .is_none()
            );
            assert!(shell.plugin.clipboard.target.is_none());
        }
        {
            let root = tempfile::tempdir().unwrap();
            let (mut shell, mut replies) = shell(root.path());
            let authority = Arc::new(Authority::new(true));
            let now = Instant::now();
            let stored = shell
                .plugin
                .clipboard
                .history
                .insert(owner(1), std::sync::Arc::clone(&authority), content(), now)
                .unwrap();
            let (tx, mut commands, _stop) = transport::channel(1).unwrap();
            shell.plugin.clipboard.channel = Some(tx.clone());
            let _ = shell.clipboard_restore(owner(1), 1, &stored.handle, "invalid", authority);
            assert!(commands.try_recv().is_err());
            let PluginCommand::Reply { result, .. } = replies.try_recv().unwrap() else {
                panic!("Expected failed restore")
            };
            assert_eq!(result["ok"], false);
            assert!(tx.try_send(Command::Collect(true)).is_ok());
            shell.clipboard_collect();
            assert!(shell.plugin.clipboard.target.is_none());
            assert!(shell.plugin.clipboard.channel.is_none());
            assert!(shell.plugin.clipboard.error.is_some());
            assert!(
                shell
                    .plugin
                    .clipboard
                    .history
                    .get(&owner(1), &stored.handle, now)
                    .is_none()
            );
        }
        // A copy the history leaves out reaches only watchers collecting since before it.
        {
            let root = tempfile::tempdir().unwrap();
            let (mut shell, mut commands) = shell(root.path());
            let started = Instant::now();
            shell.plugin.clipboard.watchers.insert(
                "fixture".into(),
                Watcher {
                    owner: owner(1),
                    authority: Arc::new(Authority::new(true)),
                    collecting: true,
                    since: started,
                },
            );
            let _ = shell.clipboard_message(Message::Event(1, Event::Withheld { started }));
            let PluginCommand::Provider { owner: to, data } = commands.try_recv().unwrap() else {
                panic!("Expected a provider event")
            };
            assert_eq!(to, owner(1));
            assert_eq!(
                data,
                serde_json::json!({"provider":"clipboard","event":"withheld"})
            );
            let earlier = started - std::time::Duration::from_secs(1);
            let _ =
                shell.clipboard_message(Message::Event(1, Event::Withheld { started: earlier }));
            assert!(commands.try_recv().is_err());
        }
    }
}
