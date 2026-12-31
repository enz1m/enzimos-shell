use super::model::Content;
use super::{
    model::{Message, Pane, Reply},
    state::{bar_center_anchor, message},
};
use crate::{Message as ShellMessage, Shell, window_settings};
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzimos_shell::{
    compositor::{PopupPlacement, ToastPlacement},
    notifications::{
        model::Action,
        preferences::Change,
        presentation::Arrivals,
        runtime::{self, Update},
        server::{self, Command},
    },
    settings::Change as SettingChange,
};
use enzui_widgets::{icon::enz_icon, text::enz_text};
use iced::{Element, Task, widget::row, window};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const ACTIVITY_FOCUS_RETRIES: u8 = 8;

impl Shell {
    /// Repositions the open center when its preferred height changes.
    fn refit_notification_center(&mut self) -> Task<ShellMessage> {
        if self.notification.content != Content::Notifications
            || self.notification.center_opening
            || !self
                .notification
                .center
                .as_ref()
                .is_some_and(|pane| pane.visible)
        {
            return Task::none();
        }
        let wanted = self.notification_center_height();
        if (wanted - self.notification.center_requested).abs() <= 0.5 {
            return Task::none();
        }
        // Remember the attempted height to avoid retrying failed placement on every message.
        self.notification.center_requested = wanted;
        self.notification_prepare_center()
    }

    pub(crate) fn notification_subscription(&self) -> iced::Subscription<ShellMessage> {
        if !enzimos_shell::desktop_session::mode().managed() {
            return iced::Subscription::none();
        }
        let service = self
            .settings_store
            .as_ref()
            .map_or_else(iced::Subscription::none, |store| {
                runtime::subscription(
                    self.root.clone(),
                    store.path().to_owned(),
                    self.notification.run,
                )
                .map(|event| message(Message::Runtime(event)))
            });
        let renew = if self.notification.toast_hovered
            || self.notification.toast_focused
            || !self.notification.held_keys.is_empty()
        {
            iced::time::every(enzimos_shell::notifications::toast::RENEW_INTERVAL)
                .map(|_| message(Message::RenewToasts))
        } else {
            iced::Subscription::none()
        };
        let now = std::time::Instant::now();
        let sliding = self.notification.toast.is_some()
            && self.notification.animating(now, self.toast_timing());
        let slide = if sliding {
            iced::window::frames().map(|_| message(Message::SlideFrame))
        } else {
            iced::Subscription::none()
        };
        iced::Subscription::batch([
            service,
            renew,
            slide,
            iced::event::listen_with(|event, _, id| match event {
                iced::Event::Mouse(iced::mouse::Event::CursorEntered) => {
                    Some(message(Message::PopupHover(id, true)))
                }
                iced::Event::Mouse(iced::mouse::Event::CursorLeft) => {
                    Some(message(Message::PopupHover(id, false)))
                }
                _ => None,
            }),
            enzimos_shell::shortcuts::subscription().map(|event| message(Message::Shortcut(event))),
        ])
    }
    pub(crate) fn notification_bell(&self) -> Element<'_, ShellMessage> {
        let count = self.notification.unread();
        let mut content = row![
            enz_icon(
                if self
                    .desired_settings
                    .notifications
                    .effective_policy(
                        self.system
                            .game_mode
                            .as_ref()
                            .is_some_and(enzimos_shell::game_mode::Status::active)
                    )
                    .dnd
                {
                    "bell-off"
                } else {
                    "bell"
                }
            )
            .size(f32::from(self.metrics.icon))
            .into_element(),
        ]
        .spacing(8)
        .align_y(iced::Alignment::Center);
        if count > 0 {
            content = content.push(
                enz_text(count.to_string())
                    .size_px(f32::from(self.metrics.text))
                    .into_element(),
            );
        }
        let bell = enzimos_shell::bar_item::trigger(
            enzui_widgets::clickable::enz_clickable(content, message(Message::Toggle)),
            self.metrics,
        )
        .align_y(iced::Alignment::Center)
        .aria_label(tr!("shell-notifications-unread", "arg0" => format!("{:}", count)))
        .id("notifications-trigger".into())
        .into_element();
        self.with_senders(bell)
    }
    pub(crate) fn notification_geometry_changed(&mut self) -> Task<ShellMessage> {
        self.notification.toast_dirty = true;
        self.notification_refresh_toasts()
    }
    pub(crate) fn notification_escape(&mut self, id: window::Id) -> Task<ShellMessage> {
        if self
            .notification
            .toast
            .as_ref()
            .is_some_and(|pane| pane.window == id)
        {
            let keys = self.notification.on_screen();
            self.notification.send(Command::Read(keys));
            if self.notification.bell {
                return Task::none();
            }
            return self.close_popup();
        }
        self.close_notifications()
    }
    pub(crate) fn notification_opened(&mut self, id: window::Id) -> Task<ShellMessage> {
        if self
            .notification
            .center
            .as_ref()
            .is_some_and(|pane| pane.window == id)
        {
            if self.notification.content == Content::Activity {
                if self.notification.activity.passive {
                    if let Some(pane) = self.notification.center.as_mut() {
                        pane.visible = true;
                        pane.started = true;
                    }
                    return Task::none();
                }
                // Opened can arrive before the first buffer maps the Wayland window.
                return self.focus_notification_panel(ACTIVITY_FOCUS_RETRIES);
            }
            let refresh = if self.notification.content == Content::Calendar {
                self.clock_refresh()
            } else {
                Task::none()
            };
            Task::batch([window::gain_focus(id), refresh])
        } else {
            if self.notification.bell
                && let Some(pane) = self
                    .notification
                    .toast
                    .as_mut()
                    .filter(|pane| pane.window == id)
            {
                pane.visible = true;
                pane.started = true;
                return self.popup_settled(self.notification.toast_serial);
            }
            Task::none()
        }
    }
    pub(crate) fn notification_preferences(&mut self) -> Task<ShellMessage> {
        let preferences = std::sync::Arc::clone(&self.desired_settings.notifications);
        let game_active = preferences.game_mode_active(
            self.system
                .game_mode
                .as_ref()
                .map(enzimos_shell::game_mode::Status::active),
            self.notification.effective_policy.as_ref(),
        );
        let policy = preferences.effective_policy(game_active);
        if self.notification.preferences.as_ref() == Some(&preferences)
            && self.notification.effective_policy.as_ref() == Some(&policy)
        {
            return Task::none();
        }
        self.notification.preferences = Some(preferences);
        self.notification.effective_policy = Some(policy.clone());
        if self.notification.ready() {
            self.notification.send(Command::Policy(policy));
        }
        self.notification.toast_dirty = true;
        let toast = self.notification_refresh_toasts();
        if self.notification.center.is_some() {
            Task::batch([toast, self.notification_prepare_center()])
        } else {
            toast
        }
    }
    pub(super) fn notification_read_visible(&mut self) {
        if self.notification.center.is_none() || self.notification.content != Content::Notifications
        {
            return;
        }
        let keys = self
            .notification
            .snapshot
            .as_ref()
            .map(|snapshot| {
                snapshot
                    .active
                    .iter()
                    .filter(|entry| entry.unread)
                    .map(|entry| entry.key)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if !keys.is_empty() {
            self.notification.send(Command::Read(keys));
        }
    }
    fn focus_notification_panel(&self, retries: u8) -> Task<ShellMessage> {
        let compositor = self.compositor.clone();
        let serial = self.notification.center_serial;
        Task::perform(
            async move { compositor.focus_notification_center().await },
            move |result| message(Message::CenterFocused(serial, retries, result)),
        )
    }

    fn activity_focus_pending(&self, serial: u64) -> bool {
        self.notification.center_serial == serial
            && self.notification.content == Content::Activity
            && !self.notification.activity.passive
            && self
                .notification
                .center
                .as_ref()
                .is_some_and(|pane| pane.visible || !pane.started)
    }

    pub(super) fn notification_open_center(&mut self) -> Task<ShellMessage> {
        self.notification.cancel_center_actions();
        let activity = self.notification.content == Content::Activity;
        let open = if let Some(pane) = self.notification.center.as_mut() {
            if pane.started {
                pane.visible = true;
                self.focus_notification_panel(if activity { ACTIVITY_FOCUS_RETRIES } else { 0 })
            } else if activity {
                Task::none()
            } else {
                window::gain_focus(pane.window)
            }
        } else if self.notification.center_opening {
            Task::none()
        } else {
            self.notification.history = false;
            self.notification.page = 0;
            self.notification.expanded = None;
            self.notification.postponing = None;
            self.notification.opened = None;
            self.notification.unfolded.clear();
            self.notification_prepare_center()
        };
        Task::batch([
            self.force_close_plugin(),
            self.force_close_overview(),
            self.close_controls_for_panel(),
            self.force_close_launcher(),
            open,
            self.notification_refresh_toasts(),
        ])
    }
    /// Re-places an open calendar popup after what it shows grew (several
    /// events or world clocks arriving after it opened); it never shrinks
    /// while open.
    pub(crate) fn refit_calendar_panel(&mut self, before: f32) -> Task<ShellMessage> {
        if self.notification.content != Content::Calendar
            || self.notification.center.is_none()
            || self.notification.center_opening
            || self.clock_panel_height() <= before + 0.5
        {
            return Task::none();
        }
        self.notification_prepare_center()
    }
    pub(super) fn notification_prepare_center(&mut self) -> Task<ShellMessage> {
        self.notification.center_serial = self.notification.center_serial.wrapping_add(1);
        self.notification.center_opening = true;
        let serial = self.notification.center_serial;
        let panel = self.panel;
        let trigger = match self.notification.content {
            Content::Calendar => "clock-trigger",
            Content::Notifications => "notifications-trigger",
            Content::Activity => self.live_anchor(),
        };
        enzimos_shell::widget_bounds::bounds(panel, trigger).then(move |anchor| match anchor {
            Some(anchor) => Task::done(message(Message::Anchor(serial, Some(anchor)))),
            None => window::size(panel)
                .map(move |size| message(Message::Anchor(serial, Some(bar_center_anchor(size))))),
        })
    }
    fn select_notification_content(
        &mut self,
        content: Content,
        toggle: bool,
    ) -> Task<ShellMessage> {
        self.cancel_panel_action();
        let same = self.notification.content == content;
        if content == Content::Activity && !self.has_live_items() {
            return Task::none();
        }
        if same && self.notification.activity.passive {
            self.notification.activity.reset_popup();
            return self.notification_open_center();
        }
        if toggle
            && same
            && (self.notification.center_opening
                || self
                    .notification
                    .center
                    .as_ref()
                    .is_some_and(|pane| pane.visible || !pane.started))
        {
            return self.close_notifications();
        }
        let close = if !same {
            self.force_close_notifications()
        } else {
            Task::none()
        };
        self.notification.content = content;
        self.media.unpin();
        if self.notification.ready() {
            self.notification.error = None;
        }
        Task::batch([close, self.notification_open_center()])
    }
    pub(crate) fn close_notifications(&mut self) -> Task<ShellMessage> {
        self.note_activity_seen();
        self.notification.activity.reset_popup();
        self.notification.cancel_center_actions();
        self.notification.center_opening = false;
        self.notification.center_serial = self.notification.center_serial.wrapping_add(1);
        if let Some(center) = self.notification.center.as_mut() {
            center.visible = false;
            if center.started {
                return Task::none();
            }
        }
        self.finish_notifications()
    }
    pub(crate) fn force_close_notifications(&mut self) -> Task<ShellMessage> {
        if let Some(pane) = &self.notification.center {
            self.cancel_panel_action_for(pane.window);
        }
        self.finish_notifications()
    }
    /// A panel that was opened, and not only shown while the pointer rests on
    /// the bar, has told of its failures.
    fn note_activity_seen(&mut self) {
        let shown = self.notification.content == Content::Activity
            && self
                .notification
                .center
                .as_ref()
                .is_some_and(|pane| pane.visible);
        self.notification.activity.seen |= shown && !self.notification.activity.passive;
    }
    pub(super) fn finish_notifications(&mut self) -> Task<ShellMessage> {
        self.note_activity_seen();
        if std::mem::take(&mut self.notification.activity.seen) {
            self.activity_seen();
        }
        self.notification.activity.reset_popup();
        self.notification.cancel_center_actions();
        self.notification.center_opening = false;
        self.notification.center_serial = self.notification.center_serial.wrapping_add(1);
        self.notification
            .center
            .take()
            .map_or_else(Task::none, |pane| self.finish_panel_close(pane.window))
    }
    pub(super) fn notification_track_leaving(&mut self) -> bool {
        let now = std::time::Instant::now();
        // Gone means no longer a toast at all, not just beyond the count the
        // window was last sized for.
        let current: Vec<_> = self
            .notification
            .toast_entries()
            .into_iter()
            .cloned()
            .collect();
        let window = self.notification.toast.is_some() && !self.notification.blocks_toasts();
        for entry in &self.notification.toast_shown {
            let id = (entry.key.epoch, entry.key.id);
            // A replaced notification keeps its toast; only one gone leaves.
            if window
                && !current.iter().any(|c| (c.key.epoch, c.key.id) == id)
                && self.notification.revealed.contains_key(&id)
            {
                self.notification.toast_leaving.entry(id).or_insert(now);
            }
        }
        let leave = self.toast_timing().leave;
        self.notification
            .toast_leaving
            .retain(|_, at| now.saturating_duration_since(*at) < leave);
        self.notification.toast_shown = self.notification.toast_display();
        !self.notification.toast_leaving.is_empty()
    }
    fn notification_start_leaving(&mut self, keys: &[enzimos_shell::notifications::model::Key]) {
        if self.notification.bell
            || self.notification.toast.is_none()
            || self.notification.blocks_toasts()
        {
            return;
        }
        let now = std::time::Instant::now();
        self.notification.toast_shown = self.notification.toast_display();
        for entry in &self.notification.toast_shown {
            let id = (entry.key.epoch, entry.key.id);
            if keys.contains(&entry.key) && self.notification.revealed.contains_key(&id) {
                self.notification.toast_leaving.entry(id).or_insert(now);
            }
        }
    }
    fn notification_action_with_token(
        &mut self,
        key: enzimos_shell::notifications::model::Key,
        action: String,
    ) -> Task<ShellMessage> {
        if self.notification.action_pending(&key)
            || self.notification.current(key).is_none_or(|entry| {
                !entry
                    .draft
                    .actions
                    .iter()
                    .any(|candidate| candidate.key == action)
            })
        {
            return Task::none();
        }
        let Some(id) = self.notification.action_source(key) else {
            return Task::none();
        };
        let Some(ticket) = self
            .notification
            .actions
            .begin(self.notification.run, id, key, action)
        else {
            return Task::none();
        };
        window::request_activation_token(id).map(move |result| {
            message(Message::InvokeWith(
                ticket,
                super::model::Token(result.ok().map(iced::window::ActivationToken::into_raw)),
            ))
        })
    }
    pub(super) fn notification_invoke_with(
        &mut self,
        ticket: super::actions::Ticket,
        token: super::model::Token,
    ) -> Task<ShellMessage> {
        if matches!(
            self.notification.actions.intent(ticket),
            Some(super::actions::Intent::Activate(_))
        ) {
            return self.notification_activate_with(ticket, token);
        }
        let source = self.notification.action_source(ticket.key);
        let Some((key, action)) =
            self.notification
                .actions
                .finish(ticket, self.notification.run, source)
        else {
            return Task::none();
        };
        if self.notification.pending.contains_key(&key)
            || self
                .notification
                .reply
                .as_ref()
                .is_some_and(|reply| reply.key == key && !reply.text.is_empty())
            || self.notification.current(key).is_none_or(|entry| {
                !entry
                    .draft
                    .actions
                    .iter()
                    .any(|candidate| candidate.key == action)
            })
        {
            return Task::none();
        }
        if self.notification.send(Command::Action {
            key,
            action: Action::Invoke(action),
            token: token.0,
        }) {
            self.notification.pending.insert(key, false);
        }
        Task::none()
    }
    pub(super) fn notification_activate_with(
        &mut self,
        ticket: super::actions::Ticket,
        token: super::model::Token,
    ) -> Task<ShellMessage> {
        let Some(entry) = self.notification.current(ticket.key).cloned() else {
            self.notification.actions.retire(ticket);
            return Task::none();
        };
        if self.notification.pending.contains_key(&ticket.key)
            || self
                .notification
                .reply
                .as_ref()
                .is_some_and(|reply| reply.key == ticket.key && !reply.text.is_empty())
            || entry
                .draft
                .actions
                .iter()
                .any(|action| action.key == "default")
        {
            self.notification.actions.retire(ticket);
            return Task::none();
        }
        let source = self.notification.action_source(ticket.key);
        let run = self.notification.run;
        let Some((target, live)) = self
            .notification
            .actions
            .dispatch_activation(ticket, run, source)
        else {
            return Task::none();
        };
        let Some(authority) = self.notification.authority.clone() else {
            self.notification.actions.retire(ticket);
            return Task::none();
        };
        let compositor = self.compositor.clone();
        let root = self.root.clone();
        Task::perform(
            async move {
                enzimos_shell::notifications::activation::activate(
                    &compositor,
                    &root,
                    entry.origin.clone(),
                    target,
                    token.0,
                    live,
                    authority,
                )
                .await
            },
            move |result| message(Message::Activated(ticket, result)),
        )
    }
    /// Pauses or resumes toasts. Pausing closes an open toast window at once
    /// (no leave animation) and reports whether one was open.
    pub(crate) fn pause_toasts(&mut self, paused: bool) -> (bool, Task<ShellMessage>) {
        self.notification.toasts_paused = paused;
        if !paused {
            return (false, self.notification_refresh_toasts());
        }
        (self.notification.toast.is_some(), self.close_popup())
    }
    pub(crate) fn notification_refresh_toasts(&mut self) -> Task<ShellMessage> {
        let bell = self
            .notification
            .effective_policy
            .as_ref()
            .is_none_or(|policy| policy.rows);
        if bell != self.notification.bell {
            let close = self.close_popup();
            self.notification.bell = bell;
            self.notification.toast_dirty = true;
            return Task::batch([close, self.notification_refresh_toasts()]);
        }
        if bell {
            return self.refresh_popup();
        }
        if self.notification_track_leaving() {
            // Resize once they have gone; until then the window keeps room.
            self.notification.toast_dirty = true;
            let leave = self.toast_timing().leave;
            let wait = self
                .notification
                .toast_leaving
                .values()
                .map(|at| leave.saturating_sub(at.elapsed()))
                .max()
                .unwrap_or_default();
            return Task::perform(async move { tokio::time::sleep(wait).await }, |()| {
                message(Message::LeftToasts)
            });
        }
        let count = self
            .notification
            .toast_entries()
            .len()
            .min(self.desired_settings.notifications.maximum_toasts as usize);
        if count == 0 {
            return self.close_popup();
        }
        self.notification.sync_hold(false);
        if self.notification.toast_opening {
            self.notification.toast_dirty = true;
            return Task::none();
        }
        let heights: Vec<f32> = self
            .notification
            .toast_entries()
            .into_iter()
            .take(count)
            .map(|entry| self.notification_card_height(entry))
            .collect();
        let overshoot = self.toast_overshoot();
        let (left, right) = self.desktop_edges();
        let start = matches!(
            self.desired_settings.notifications.position,
            enzimos_shell::notifications::preferences::Position::TopLeft
                | enzimos_shell::notifications::preferences::Position::BottomLeft
        );
        let (_, edge_margin) = enzimos_shell::notifications::card::toast_edge(
            if start { left } else { right },
            self.metrics.islands.is_some(),
        );
        if !self.notification.toast_dirty
            && count == self.notification.toast_requested
            && overshoot == self.notification.toast_overshoot
            && edge_margin == self.notification.toast_edge_margin
            && heights == self.notification.toast_heights
            && self.notification.toast.is_some()
        {
            // The window fits already (a newcomer the same height as the one
            // it replaces): it still has to slide in.
            return self.notification_schedule_reveals(false);
        }
        self.notification.toast_dirty = false;
        self.notification.toast_opening = true;
        let mut stack = [0.0; 5];
        for (slot, height) in stack.iter_mut().zip(&heights) {
            *slot = *height;
        }
        if count >= 2 {
            stack[count - 1] += enzimos_shell::notifications::card::DISMISS_ALL_ROW;
        }
        // Keep the window height to avoid recentering a stale buffer. Unused space remains
        // input-transparent.
        if let Some(pane) = &self.notification.toast {
            let used: f32 = stack[..count].iter().sum::<f32>()
                + enzimos_shell::notifications::card::STACK_GAP * (count.saturating_sub(1)) as f32
                + 2.0 * enzimos_shell::notifications::card::SHADOW_MARGIN;
            let floor = pane.geometry.height;
            if used < floor {
                stack[count - 1] += floor - used;
            }
        }
        self.notification.toast_heights = heights;
        self.notification.toast_serial = self.notification.toast_serial.wrapping_add(1);
        let serial = self.notification.toast_serial;
        self.notification.toast_pending_edge_margin = edge_margin;
        let placement = ToastPlacement {
            bar: self.bar,
            metrics: self.metrics,
            left,
            right,
            position: self.desired_settings.notifications.position,
            width: self.notification_width(),
            heights: stack,
            count,
            overshoot,
        };
        let compositor = self.compositor.clone();
        Task::perform(
            async move { compositor.prepare_notification_toasts(placement).await },
            move |result| message(Message::ToastPrepared(serial, count, overshoot, result)),
        )
    }
    // Slides the shown toasts that have not appeared yet in, one after
    // another, top first; a newly opened window first gets time to map.
    fn notification_schedule_reveals(&mut self, opened: bool) -> Task<ShellMessage> {
        let timing = self.toast_timing();
        let shown: Vec<_> = self
            .notification
            .toast_entries()
            .into_iter()
            .take(self.notification.toast_count)
            .map(|entry| (entry.key.epoch, entry.key.id))
            .collect();
        let active: std::collections::BTreeSet<_> = self
            .notification
            .snapshot
            .iter()
            .flat_map(|snapshot| {
                snapshot
                    .active
                    .iter()
                    .map(|entry| (entry.key.epoch, entry.key.id))
            })
            .collect();
        self.notification
            .revealed
            .retain(|key, _| active.contains(key));
        self.notification
            .reveal_scheduled
            .retain(|key| active.contains(key));
        let now = std::time::Instant::now();
        if timing.reduced {
            for key in shown {
                self.notification.reveal_scheduled.insert(key);
                self.notification
                    .revealed
                    .entry(key)
                    .or_insert((now, false));
            }
            self.notification.reveal_last = None;
            return Task::none();
        }
        let mut at = now
            + if opened {
                timing.mapping
            } else {
                timing.update
            };
        if let Some(last) = self.notification.reveal_last {
            at = at.max(last + timing.step);
        }
        let mut tasks = Vec::new();
        for key in shown {
            if !self.notification.reveal_scheduled.insert(key) {
                continue;
            }
            self.notification.reveal_last = Some(at);
            tasks.push(Task::perform(
                async move { tokio::time::sleep_until(at.into()).await },
                move |()| message(Message::Reveal(key)),
            ));
            at += timing.step;
        }
        Task::batch(tasks)
    }
    pub(crate) fn post_desktop_update(&mut self) {
        if self.desktop_update_pending && self.notification.send(Command::PostDesktopUpdate) {
            self.desktop_update_pending = false;
        }
    }

    fn post_alarms(&mut self) {
        if self.notification.ready() {
            let clock_24h = self.desired_settings.session.clock_24h;
            for notice in std::mem::take(&mut self.notification.waiting_alarms) {
                self.notification.send(Command::Alarm(notice, clock_24h));
            }
        }
    }

    pub(crate) fn notification_message(&mut self, event: Message) -> Task<ShellMessage> {
        let task = self.notification_event(event);
        Task::batch([task, self.refit_notification_center()])
    }
    fn notification_event(&mut self, event: Message) -> Task<ShellMessage> {
        match event {
            Message::AiComponent(component) => {
                if let Some(component) = component {
                    self.notification.send(Command::PostAiComponent(component));
                }
                Task::none()
            }
            Message::Memory(notice) => {
                self.notification.send(Command::Memory(notice));
                Task::none()
            }
            Message::Maintenance(change) => {
                use enzimos_shell::notifications::maintenance::Change;
                self.notification.send(match change {
                    Change::Update(value) => Command::UpdateStatus(value),
                    Change::Storage(value) => Command::LowStorage(value),
                });
                Task::none()
            }
            Message::Drivers(notice) => {
                let Some(notice) = notice else {
                    return Task::none();
                };
                self.notification.send(Command::PostDrivers(notice));
                // Keep listening: the next new driver or finished background install.
                Task::perform(enzimos_shell::hardware_drivers::next_notice(), |notice| {
                    message(Message::Drivers(notice))
                })
            }
            Message::Mesh(notice) => {
                let Some(notice) = notice else {
                    return Task::none();
                };
                self.notification.send(Command::PostMesh(notice));
                Task::perform(enzimos_shell::mesh::next_notice(), |notice| {
                    message(Message::Mesh(notice))
                })
            }
            Message::Alarm(notice) => {
                let live = self.live_alarm(&notice);
                self.notification.waiting_alarms.push(notice);
                self.post_alarms();
                live
            }
            Message::SetupWork(work) => {
                self.notification.send(Command::SetupWork(work));
                Task::none()
            }
            Message::Runtime(event) if event.run != self.notification.run => Task::none(),
            Message::Runtime(event) => match event.update {
                Update::Ready {
                    epoch,
                    commands,
                    authority,
                } => {
                    self.notification.actions.cancel();
                    self.notification.epoch = Some(epoch);
                    self.notification.channel = Some(commands);
                    self.notification.authority = Some(authority);
                    self.notification.error = None;
                    if let Some(policy) = &self.notification.effective_policy {
                        self.notification.send(Command::Policy(policy.clone()));
                    }
                    self.post_desktop_update();
                    self.post_alarms();
                    enzimos_shell::alarms::repeat();
                    let setup = if std::mem::replace(&mut self.notification.setup_watched, true) {
                        Task::none()
                    } else {
                        Task::batch([
                            Task::run(setup_work_changes(), |work| {
                                message(Message::SetupWork(work))
                            }),
                            Task::run(enzimos_shell::notifications::memory::changes(), |notice| {
                                message(Message::Memory(notice))
                            }),
                            Task::run(
                                enzimos_shell::notifications::maintenance::changes(),
                                |change| message(Message::Maintenance(change)),
                            ),
                        ])
                    };
                    let drivers = if std::mem::replace(&mut self.notification.drivers_watched, true)
                    {
                        Task::none()
                    } else {
                        Task::perform(enzimos_shell::hardware_drivers::next_notice(), |notice| {
                            message(Message::Drivers(notice))
                        })
                    };
                    let mesh = if drivers.units() == 0 {
                        Task::none()
                    } else {
                        Task::perform(enzimos_shell::mesh::next_notice(), |notice| {
                            message(Message::Mesh(notice))
                        })
                    };
                    Task::batch([
                        setup,
                        drivers,
                        mesh,
                        Task::perform(enzimos_shell::ai_components::notice(), |component| {
                            message(Message::AiComponent(component))
                        }),
                    ])
                }
                Update::Snapshot(snapshot) => {
                    if self.notification.epoch != Some(snapshot.epoch) {
                        return Task::none();
                    }
                    let keys: Vec<_> = snapshot.active.iter().map(|entry| entry.key).collect();
                    self.notification.snapshot = Some(snapshot);
                    let _ = self.plugin_notifications_publish();
                    let actionable: Vec<_> = keys
                        .iter()
                        .copied()
                        .filter(|key| self.notification.action_source(*key).is_some())
                        .collect();
                    self.notification.actions.retain_keys(&actionable);
                    let visible = if self.notification.bell {
                        self.popup_entries().first().map(|entry| entry.key)
                    } else {
                        self.notification
                            .toast_entries()
                            .first()
                            .map(|entry| entry.key)
                    };
                    self.notification.arrivals.sync(keys, visible);
                    self.notification_read_visible();
                    Task::batch([
                        self.notification_refresh_toasts(),
                        self.sync_activity_panel(),
                    ])
                }
                Update::Storage(result) => {
                    self.notification.storage_error = result.err();
                    Task::none()
                }
                Update::Operation(server::Event::Action { key, result }) => {
                    let reply = self.notification.pending.remove(&key) == Some(true);
                    if let Err(error) = result {
                        self.notification.error = Some(error);
                    } else if reply
                        && self
                            .notification
                            .reply
                            .as_ref()
                            .is_some_and(|draft| draft.key == key)
                    {
                        self.notification.reply = None;
                        self.notification.error = None;
                    }
                    Task::none()
                }
                Update::Operation(
                    server::Event::Policy(result)
                    | server::Event::PostedCapture(result)
                    | server::Event::PostedMaintenance(result)
                    | server::Event::PostedAiComponent(result)
                    | server::Event::PostedDrivers(result)
                    | server::Event::PostedMesh(result)
                    | server::Event::PostedSetupWork(result),
                ) => {
                    if let Err(error) = result {
                        self.notification.error = Some(error);
                    }
                    Task::none()
                }
                Update::Operation(server::Event::Reopen {
                    key,
                    origin,
                    target,
                    token,
                }) => {
                    let Some(authority) = self.notification.authority.clone() else {
                        self.notification.pending.remove(&key);
                        return Task::none();
                    };
                    let compositor = self.compositor.clone();
                    let root = self.root.clone();
                    Task::perform(
                        async move {
                            enzimos_shell::notifications::activation::activate(
                                &compositor,
                                &root,
                                *origin,
                                Some(target),
                                token,
                                Arc::new(AtomicBool::new(true)),
                                authority,
                            )
                            .await
                        },
                        move |result| message(Message::Reopened(key, result)),
                    )
                }
                Update::Operation(server::Event::OpenedCapture) => self.close_notifications(),
                Update::Operation(server::Event::Launch(app)) => {
                    let compositor = self.compositor.clone();
                    let root = self.root.clone();
                    Task::batch([
                        self.close_notifications(),
                        self.close_controls_for_panel(),
                        Task::perform(
                            async move { compositor.launch_dock_app(&root, app).await },
                            ShellMessage::NoticePosted,
                        ),
                    ])
                }
                Update::Operation(server::Event::ReviewRepair) => Task::batch([
                    self.close_notifications(),
                    self.close_controls_for_panel(),
                    Task::perform(
                        async {
                            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                            tokio::process::Command::new(exe)
                                .arg("--repair-system")
                                .spawn()
                                .map_err(|e| e.to_string())?
                                .wait()
                                .await
                                .map_err(|e| e.to_string())?;
                            Ok(())
                        },
                        ShellMessage::NoticePosted,
                    ),
                ]),
                Update::Operation(server::Event::ReviewUpdate(app)) => Task::batch([
                    self.close_notifications(),
                    self.close_controls_for_panel(),
                    Task::perform(
                        async move {
                            let mut child = tokio::process::Command::new("/usr/bin/enzim-store")
                                .arg(format!("enzim-store:review/{app}"))
                                .spawn()
                                .map_err(|error| error.to_string())?;
                            tokio::spawn(async move {
                                let _ = child.wait().await;
                            });
                            Ok(())
                        },
                        ShellMessage::NoticePosted,
                    ),
                ]),
                Update::Operation(server::Event::AppPermissions(app)) => {
                    let compositor = self.compositor.clone();
                    let root = self.root.clone();
                    Task::batch([
                        self.close_notifications(),
                        self.close_controls_for_panel(),
                        Task::perform(
                            async move { compositor.launch_app_permissions(&root, &app).await },
                            ShellMessage::NoticePosted,
                        ),
                    ])
                }
                Update::Operation(server::Event::Settings(route)) => {
                    let compositor = self.compositor.clone();
                    let root = self.root.clone();
                    Task::batch([
                        self.close_notifications(),
                        self.close_controls_for_panel(),
                        Task::perform(
                            async move { compositor.launch_settings_page(&root, route).await },
                            ShellMessage::NoticePosted,
                        ),
                    ])
                }
                Update::Operation(server::Event::Confirm(action)) => {
                    let close = self.close_notifications();
                    let open = if self.control_requested || self.control_visible {
                        Task::none()
                    } else {
                        self.update_chrome(ShellMessage::ToggleControls)
                    };
                    let confirm = self.update_chrome(ShellMessage::Confirm(action));
                    // A notification must never start an unattended countdown.
                    self.confirm_deadline = None;
                    Task::batch([close, open, confirm])
                }
                Update::Operation(server::Event::Ready(_)) => Task::none(),
                Update::Stopped(error) => {
                    if let Some(authority) = self.notification.authority.take() {
                        authority.store(false, Ordering::Release);
                    }
                    self.notification.channel = None;
                    self.notification.epoch = None;
                    self.notification.snapshot = None;
                    let _ = self.plugin_notifications_publish();
                    self.notification.arrivals = Arrivals::default();
                    self.notification.pending.clear();
                    self.notification.actions.cancel();
                    self.notification.error = Some(error);
                    self.notification_refresh_toasts()
                }
            },
            Message::Shortcut(enzimos_shell::shortcuts::Event::ReceiverInstalled(receiver)) => {
                let compositor = self.compositor.clone();
                Task::perform(
                    async move { compositor.install_notification_shortcut(receiver).await },
                    |result| message(Message::ShortcutBound(result)),
                )
            }
            Message::Shortcut(enzimos_shell::shortcuts::Event::OpenNotifications) => Task::batch([
                self.close_search(),
                self.select_notification_content(Content::Notifications, false),
            ]),
            Message::Shortcut(enzimos_shell::shortcuts::Event::OpenSearch) => {
                self.search_message(crate::quick_search::Message::Toggle)
            }
            Message::Shortcut(enzimos_shell::shortcuts::Event::OpenAssistant) => {
                self.open_assistant()
            }
            Message::Shortcut(enzimos_shell::shortcuts::Event::Unavailable(error)) => {
                self.notification.shortcut_error = Some(error);
                Task::none()
            }
            Message::ShortcutBound(result) => {
                self.notification.shortcut_error = result.err();
                Task::none()
            }
            Message::CenterFocused(serial, retries, result) => {
                let Err(error) = result else {
                    return Task::none();
                };
                let activity = self.activity_focus_pending(serial);
                if activity && let Some(remaining) = retries.checked_sub(1) {
                    self.quiet = true;
                    return Task::perform(
                        async {
                            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                        },
                        move |()| message(Message::RetryActivityFocus(serial, remaining)),
                    );
                }
                if activity
                    || (serial == self.notification.center_serial
                        && self
                            .notification
                            .center
                            .as_ref()
                            .is_some_and(|pane| pane.visible))
                {
                    self.notification.error = Some(error);
                }
                Task::none()
            }
            Message::RetryActivityFocus(serial, remaining) => {
                self.quiet = true;
                if self.activity_focus_pending(serial) {
                    self.focus_notification_panel(remaining)
                } else {
                    Task::none()
                }
            }
            Message::Toggle => self.select_notification_content(Content::Notifications, true),
            Message::ToggleCalendar => self.select_notification_content(Content::Calendar, true),
            Message::ToggleActivity => self.select_notification_content(Content::Activity, true),
            Message::ActivityTriggerHover(inside) => self.activity_hover(true, inside),
            Message::ActivityHoverElapsed(revision) => self.activity_hover_elapsed(revision),
            Message::ActivityPointerChecked(revision, inside) => {
                self.activity_pointer_checked(revision, inside)
            }
            Message::ToastOpened(id) => {
                // A close issued before the runtime registers the window has no effect.
                // Retire that late surface even if another toast has taken its place.
                if self.notification.toast.as_ref().is_some_and(|pane| pane.window == id) {
                    Task::done(ShellMessage::Opened(id))
                } else {
                    window::close(id)
                }
            }
            Message::Hidden(id) => {
                if self
                    .notification
                    .center
                    .as_ref()
                    .is_some_and(|pane| pane.window == id && !pane.visible)
                {
                    self.finish_notifications()
                } else if self.notification.bell
                    && self
                        .notification
                        .toast
                        .as_ref()
                        .is_some_and(|pane| pane.window == id && !pane.visible)
                {
                    self.close_popup()
                } else {
                    Task::none()
                }
            }
            Message::PopupAnchor(serial, anchor) => self.popup_anchored(serial, Some(anchor)),
            Message::PopupSettled(serial) => self.popup_settled(serial),
            Message::PopupPrepared(serial, result) => self.popup_prepared(serial, result),
            Message::Anchor(serial, anchor) => {
                if serial != self.notification.center_serial || !self.notification.center_opening {
                    return Task::none();
                }
                let (left, right) = self.desktop_edges();
                let Some(anchor) = anchor else {
                    self.notification.center_opening = false;
                    self.notification.activity.reset_popup();
                    self.notification.error =
                        Some(tr("shell-notification-center-anchor-is-unavailable").into());
                    return Task::none();
                };
                if self.notification.content == Content::Activity {
                    self.notification.activity.trigger_bounds = Some(anchor);
                }
                let placement = PopupPlacement {
                    bar: self.bar,
                    left,
                    right,
                    metrics: self.metrics,
                    anchor: Some(anchor),
                    body: if self.notification.content == Content::Calendar {
                        iced::Size::new(392.0, self.clock_panel_height())
                    } else if self.notification.content == Content::Activity {
                        let size = self.activity_panel_size();
                        self.notification.center_requested = size.height;
                        size
                    } else {
                        self.notification.center_requested = self.notification_center_height();
                        iced::Size::new(
                            self.notification_width(),
                            self.notification.center_requested,
                        )
                    },
                };
                let compositor = self.compositor.clone();
                let passive = self.notification.activity.passive;
                Task::perform(
                    async move {
                        compositor
                            .prepare_notification_center(placement, passive)
                            .await
                    },
                    move |result| message(Message::CenterPrepared(serial, result)),
                )
            }
            Message::CenterPrepared(serial, result) => {
                if serial != self.notification.center_serial || !self.notification.center_opening {
                    return Task::none();
                }
                self.notification.center_opening = false;
                match result {
                    Err(error) => {
                        self.notification.activity.reset_popup();
                        self.notification.error = Some(error);
                        Task::none()
                    }
                    Ok(geometry) => {
                        let size = self.popover_window(&geometry);
                        if let Some(pane) = self.notification.center.as_mut() {
                            // The compositor gives the open panel its new size.
                            pane.geometry = geometry;
                            return Task::none();
                        }
                        let (id, open) = window::open(window_settings(
                            "dev.enzim.NotificationCenter",
                            size.width,
                            size.height,
                        ));
                        self.notification.center = Some(Pane {
                            window: id,
                            geometry,
                            visible: false,
                            started: false,
                        });
                        self.notification_read_visible();
                        open.map(ShellMessage::Opened)
                    }
                }
            }
            Message::ToastPrepared(serial, count, overshoot, result) => {
                if serial != self.notification.toast_serial || !self.notification.toast_opening {
                    return Task::none();
                }
                self.notification.toast_opening = false;
                match result {
                    Err(error) => {
                        self.notification.error = Some(error);
                        Task::none()
                    }
                    Ok(geometry) => {
                        let size = iced::Size::new(geometry.width, geometry.height);
                        let fitted = enzimos_shell::compositor::fitted_toasts(
                            &self.notification.toast_heights,
                            geometry.height,
                        )
                        .max(1);
                        self.notification.toast_count = count.min(fitted);
                        self.notification.toast_shown = self.notification.toast_display();
                        self.notification.toast_requested = count;
                        self.notification.toast_overshoot = overshoot;
                        self.notification.toast_edge_margin =
                            self.notification.toast_pending_edge_margin;
                        let task_kind = if self.notification.toast.is_some() {
                            TaskKind::Resized
                        } else {
                            TaskKind::Opened
                        };
                        let task = if let Some(pane) = self.notification.toast.as_mut() {
                            pane.geometry = geometry;
                            window::resize(pane.window, size)
                        } else {
                            // Without client size limits, a commit made before the client takes
                            // a new size cannot make the compositor clamp and re-centre the stack.
                            let (id, open) = window::open(window::Settings {
                                resizable: true,
                                ..window_settings(
                                    "dev.enzim.NotificationToasts",
                                    size.width,
                                    size.height,
                                )
                            });
                            self.notification.toast = Some(Pane {
                                window: id,
                                geometry,
                                visible: true,
                                started: true,
                            });
                            open.map(|id| message(Message::ToastOpened(id)))
                        };
                        self.notification.sync_hold(false);
                        let reveal = self
                            .notification_schedule_reveals(matches!(task_kind, TaskKind::Opened));
                        if self.notification.toast_dirty {
                            Task::batch([task, reveal, self.notification_refresh_toasts()])
                        } else {
                            Task::batch([task, reveal])
                        }
                    }
                }
            }
            Message::PopupHover(id, inside)
                if self.notification.content == Content::Activity
                    && self.notification.owns_center(id) =>
            {
                self.activity_hover(false, inside)
            }
            Message::PopupHover(id, hovered) => {
                if self
                    .notification
                    .toast
                    .as_ref()
                    .is_some_and(|pane| pane.window == id)
                {
                    self.notification.toast_hovered = hovered;
                    if self.notification.bell && !hovered && self.notification.reply.is_none() {
                        // A click left the keyboard here, which alone does not
                        // keep the pop-ups open.
                        self.notification.toast_focused = false;
                        self.notification.postponing = None;
                        self.notification.expanded = None;
                    }
                    self.notification.sync_hold(false);
                    if self.notification.bell && !hovered {
                        return self.refresh_popup();
                    }
                }
                Task::none()
            }
            Message::Reveal(key) => {
                if !self.notification.revealed.contains_key(&key) {
                    let push = self.notification.shown_revealed();
                    self.notification
                        .revealed
                        .insert(key, (std::time::Instant::now(), push));
                }
                Task::none()
            }
            Message::SlideFrame => {
                self.redraw_only = self.notification.toast.as_ref().map(|pane| pane.window);
                Task::none()
            }
            Message::LeftToasts => self.notification_refresh_toasts(),
            Message::RenewToasts => {
                self.notification.sync_hold(true);
                Task::none()
            }
            Message::Dnd(value) => {
                self.save_setting(SettingChange::Notification(Change::Dnd(value)))
            }
            Message::Retry => {
                if let Some(authority) = self.notification.authority.take() {
                    authority.store(false, Ordering::Release);
                }
                self.notification.run = self.notification.run.wrapping_add(1);
                self.notification.channel = None;
                self.notification.snapshot = None;
                let _ = self.plugin_notifications_publish();
                self.notification.arrivals = Arrivals::default();
                self.notification.epoch = None;
                self.notification.pending.clear();
                self.notification.actions.cancel();
                self.notification.error = None;
                self.notification_refresh_toasts()
            }
            Message::History(history) => {
                self.notification.actions.cancel();
                self.notification.history = history;
                self.notification.page = 0;
                Task::none()
            }
            Message::HistoryQuery(query) => {
                if query.chars().count() > 128 {
                    self.notification.error =
                        Some(tr("shell-history-search-is-limited-to-128-characters").into());
                    return Task::none();
                }
                self.notification.history_query = query;
                self.notification.page = 0;
                self.notification.expanded_history = None;
                Task::none()
            }
            Message::HistoricalDetails(id) => {
                self.notification.expanded_history =
                    if self.notification.expanded_history == Some(id) {
                        None
                    } else {
                        Some(id)
                    };
                Task::none()
            }
            Message::Page(page) => {
                self.notification.actions.cancel();
                self.notification.page = page.min(32);
                Task::none()
            }
            Message::OpenAt(key) => {
                let open = if self.notification.center.is_some()
                    && self.notification.content == Content::Notifications
                {
                    Task::none()
                } else {
                    self.notification_message(Message::Toggle)
                };
                self.notification.history = false;
                self.notification.opened = Some(key);
                self.notification.expanded = Some(key);
                open
            }
            Message::Postpone(key) => {
                let asked = self.notification.postponing == Some(key);
                self.notification.postponing = (!asked).then_some(key);
                self.notification.expanded = (!asked).then_some(key);
                if self.notification.bell {
                    self.refresh_popup()
                } else {
                    Task::none()
                }
            }
            Message::Later(key, when) => {
                let free = !self.notification.action_pending(&key)
                    && self
                        .notification
                        .reply
                        .as_ref()
                        .is_none_or(|reply| reply.key != key || reply.text.is_empty());
                if free
                    && let Some(until) = when.at()
                    && self.notification.send(Command::Later(key, until))
                {
                    self.notification.postponing = None;
                    self.notification.expanded = None;
                    self.notification_start_leaving(&[key]);
                }
                Task::none()
            }
            Message::Expand(key) => {
                self.notification.postponing = None;
                self.notification.expanded = if self.notification.expanded == Some(key) {
                    None
                } else {
                    Some(key)
                };
                if self.notification.bell {
                    self.refresh_popup()
                } else {
                    Task::none()
                }
            }
            Message::Unfold(group) => {
                self.notification.unfolded.insert(group);
                Task::none()
            }
            Message::Reply(key) => {
                if self.notification.action_pending(&key) {
                    return Task::none();
                }
                if self
                    .notification
                    .current(key)
                    .is_none_or(|entry| entry.draft.reply.is_none())
                {
                    return Task::none();
                }
                if self
                    .notification
                    .reply
                    .as_ref()
                    .is_some_and(|reply| reply.key != key && !reply.text.is_empty())
                {
                    self.notification.error = Some(
                        tr("shell-send-or-discard-the-existing-reply-before-starting-another")
                            .into(),
                    );
                    return Task::none();
                }
                let mut suggest = Task::none();
                if self
                    .notification
                    .reply
                    .as_ref()
                    .is_none_or(|reply| reply.key != key)
                {
                    self.notification.reply = Some(Reply {
                        key,
                        text: String::new(),
                        suggested: super::suggest::Suggested::None,
                    });
                    suggest = self.suggest_replies(key);
                }
                // A shown toast takes the reply itself; the centre is only
                // for messages that are no longer on screen.
                let shown = self.notification.toast.is_some()
                    && !self.notification.blocks_toasts()
                    && self
                        .notification
                        .toast_entries()
                        .iter()
                        .any(|entry| entry.key == key);
                if shown {
                    self.notification.error = None;
                    let window = self.notification.toast.as_ref().map(|pane| pane.window);
                    let refresh = self.notification_refresh_toasts();
                    return Task::batch([
                        suggest,
                        refresh,
                        window.map_or_else(Task::none, |id| {
                            window::gain_focus(id).chain(iced_runtime::widget::operation::focus(
                                "notification-toast-reply",
                            ))
                        }),
                    ]);
                }
                self.notification.history = false;
                self.notification.expanded = Some(key);
                self.notification.error = None;
                self.notification.focus_reply = true;
                if let Some(pane) = &self.notification.center {
                    let id = pane.window;
                    self.notification.focus_reply = false;
                    Task::batch([
                        suggest,
                        window::gain_focus(id)
                            .chain(iced_runtime::widget::operation::focus("notification-reply")),
                    ])
                } else {
                    Task::batch([
                        suggest,
                        self.force_close_plugin(),
                        self.close_controls_for_panel(),
                        self.force_close_overview(),
                        self.force_close_launcher(),
                        self.notification_prepare_center(),
                        self.notification_refresh_toasts(),
                    ])
                }
            }
            Message::Suggested(key, replies) => self.replies_suggested(key, replies),
            Message::Suggest(key, words) => {
                let field = if self.notification.toast.is_some() {
                    "notification-toast-reply"
                } else {
                    "notification-reply"
                };
                Task::done(message(Message::EditReply(key, words)))
                    .chain(iced_runtime::widget::operation::focus(field))
                    .chain(iced_runtime::widget::operation::move_cursor_to_end(field))
            }
            Message::EditReply(key, text) => {
                if text.len() > 16384 || text.chars().count() > 4096 || text.contains('\0') {
                    self.notification.error =
                        Some(tr("shell-reply-exceeds-4096-characters-or-contains-a-nul").into());
                    return Task::none();
                }
                if !self.notification.action_pending(&key)
                    && let Some(reply) = self
                        .notification
                        .reply
                        .as_mut()
                        .filter(|reply| reply.key == key)
                {
                    reply.text = text;
                }
                Task::none()
            }
            Message::SendReply(key) => {
                if self.notification.action_pending(&key)
                    || self.notification.current(key).is_none()
                {
                    self.notification.error = Some(
                        tr("shell-notification-changed-or-closed-the-draft-was-not-sent").into(),
                    );
                    return Task::none();
                }
                if let Some(reply) = self
                    .notification
                    .reply
                    .as_ref()
                    .filter(|reply| reply.key == key && !reply.text.trim().is_empty())
                {
                    let command = Command::Action {
                        key,
                        action: Action::Reply(reply.text.clone()),
                        token: None,
                    };
                    if self.notification.send(command) {
                        self.notification.pending.insert(key, true);
                    }
                }
                Task::none()
            }
            Message::DiscardReply => {
                if self
                    .notification
                    .reply
                    .as_ref()
                    .is_none_or(|reply| !self.notification.action_pending(&reply.key))
                {
                    self.notification.reply = None;
                    self.notification.error = None;
                }
                self.notification_refresh_toasts()
            }
            Message::Invoke(key, action) => {
                if self.notification.action_pending(&key) {
                    return Task::none();
                }
                if self
                    .notification
                    .reply
                    .as_ref()
                    .is_some_and(|reply| reply.key == key && !reply.text.is_empty())
                {
                    self.notification.error =
                        Some(tr("shell-send-or-discard-the-reply-before-another-action").into());
                    return Task::none();
                }
                self.notification_action_with_token(key, action)
            }
            Message::InvokeWith(ticket, token) => self.notification_invoke_with(ticket, token),
            Message::DismissAll => {
                // A notification with a running action or an unsent reply keeps
                // its card, as a single dismiss would.
                let keys: Vec<_> = self
                    .notification
                    .current_entries()
                    .into_iter()
                    .filter(|entry| entry.clears_with_others())
                    .map(|entry| entry.key)
                    .filter(|key| {
                        !self.notification.action_pending(key)
                            && self
                                .notification
                                .reply
                                .as_ref()
                                .is_none_or(|reply| reply.key != *key || reply.text.is_empty())
                    })
                    .collect();
                let sent: Vec<_> = keys
                    .into_iter()
                    .filter(|key| self.notification.send(Command::Dismiss(*key)))
                    .collect();
                self.notification_start_leaving(&sent);
                Task::none()
            }
            Message::Dismiss(key) => {
                if self.notification.action_pending(&key) {
                    return Task::none();
                }
                if self
                    .notification
                    .reply
                    .as_ref()
                    .is_some_and(|reply| reply.key == key && !reply.text.is_empty())
                {
                    self.notification.error = Some(
                        tr("shell-discard-the-reply-before-dismissing-this-notification").into(),
                    );
                    return Task::none();
                }
                // The card starts leaving at the click, not when the server
                // has answered.
                if self.notification.send(Command::Dismiss(key)) {
                    self.notification_start_leaving(&[key]);
                }
                Task::none()
            }
            Message::Activate(key) => {
                let Some(entry) = self.notification.current(key).cloned() else {
                    return Task::none();
                };
                if self.notification.action_source(key).is_none()
                    || self.notification.action_pending(&key)
                {
                    return Task::none();
                }
                let default = entry
                    .draft
                    .actions
                    .iter()
                    .any(|action| action.key == "default");
                if default {
                    return self.notification_action_with_token(key, "default".into());
                }
                if self
                    .notification
                    .reply
                    .as_ref()
                    .is_some_and(|reply| reply.key == key && !reply.text.is_empty())
                {
                    self.notification.error =
                        Some(tr("shell-send-or-discard-the-reply-before-opening-this-app").into());
                    return Task::none();
                }
                let target = match enzimos_shell::notifications::activation::target(
                    &self.root,
                    &entry.origin,
                ) {
                    Ok(target) => target,
                    Err(error) => {
                        self.notification.error = Some(error);
                        return Task::none();
                    }
                };
                let Some(id) = self.notification.action_source(key) else {
                    return Task::none();
                };
                let Some(ticket) = self.notification.actions.begin_intent(
                    self.notification.run,
                    id,
                    key,
                    super::actions::Intent::Activate(target),
                ) else {
                    return Task::none();
                };
                window::request_activation_token(id).map(move |result| {
                    message(Message::InvokeWith(
                        ticket,
                        super::model::Token(
                            result.ok().map(iced::window::ActivationToken::into_raw),
                        ),
                    ))
                })
            }
            Message::Activated(ticket, result) => {
                if self.notification.actions.completed(ticket) {
                    match result {
                        Ok(()) => {
                            self.notification.send(Command::Read(vec![ticket.key]));
                        }
                        Err(error) => self.notification.error = Some(error),
                    }
                }
                Task::none()
            }
            Message::Reopened(key, result) => {
                self.notification.pending.remove(&key);
                match result {
                    Ok(()) => {
                        let resident = self
                            .notification
                            .current(key)
                            .is_some_and(|entry| entry.draft.resident);
                        self.notification.send(if resident {
                            Command::Read(vec![key])
                        } else {
                            Command::Dismiss(key)
                        });
                    }
                    Err(error) => self.notification.error = Some(error),
                }
                Task::none()
            }
            Message::HideToasts => {
                let keys: Vec<_> = self
                    .notification
                    .toast_entries()
                    .into_iter()
                    .filter(|entry| !entry.is_ringing())
                    .map(|entry| entry.key)
                    .collect();
                if !keys.is_empty() && self.notification.send(Command::Read(keys.clone())) {
                    self.notification.actions.cancel();
                    self.notification_start_leaving(&keys);
                }
                Task::none()
            }
            Message::ClearHistory => {
                self.save_setting(SettingChange::Notification(Change::ClearHistory))
            }
        }
    }
    pub(crate) fn notification_window(
        &mut self,
        id: window::Id,
        event: &window::Event,
    ) -> Task<ShellMessage> {
        if self
            .notification
            .center
            .as_ref()
            .is_some_and(|pane| pane.window == id)
        {
            match event {
                window::Event::Focused => {
                    if self.notification.content == Content::Activity {
                        self.notification.activity.reset_popup();
                    }
                    if let Some(pane) = self.notification.center.as_mut() {
                        pane.visible = true;
                        pane.started = true;
                    }
                    if self.notification.focus_reply {
                        self.notification.focus_reply = false;
                        return iced_runtime::widget::operation::focus("notification-reply");
                    }
                }
                window::Event::CloseRequested => return self.close_notifications(),
                window::Event::Closed => {
                    self.notification.activity.reset_popup();
                    self.notification.cancel_center_actions();
                    self.notification.center = None;
                    return self.notification_refresh_toasts();
                }
                _ => (),
            }
        } else if self
            .notification
            .toast
            .as_ref()
            .is_some_and(|pane| pane.window == id)
        {
            match event {
                window::Event::Resized(size) => return self.popup_resized(size.height),
                window::Event::Focused | window::Event::Unfocused => {
                    self.notification.toast_focused = matches!(event, window::Event::Focused);
                    self.notification.sync_hold(false);
                }
                window::Event::CloseRequested | window::Event::Closed => {
                    return self.close_popup();
                }
                _ => (),
            }
        }
        Task::none()
    }
}

enum TaskKind {
    Opened,
    Resized,
}

// Yields each change in first-boot setup work, ending with `None` once it
// finishes; yields nothing when no setup work is pending.
fn setup_work_changes()
-> impl iced::futures::Stream<Item = Option<enzimos_shell::system_settings::SetupWork>> {
    use enzimos_shell::desktop_session::{Mode, mode, remote};

    let installed = mode() == Mode::Installed && !remote();
    iced::futures::stream::unfold(
        (installed, None),
        |(watching, shown): (bool, Option<enzimos_shell::system_settings::SetupWork>)| async move {
            if !watching {
                return None;
            }
            loop {
                if shown.is_some() {
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                }
                let work = enzimos_shell::system_settings::setup_work().await;
                match (shown, work) {
                    (None, None) => return None,
                    (Some(_), None) => return Some((None, (false, None))),
                    (_, Some(work)) if shown != Some(work) => {
                        return Some((Some(work), (true, Some(work))));
                    }
                    _ => {}
                }
            }
        },
    )
}
