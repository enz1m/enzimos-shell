//! Pop-ups that grow out of the bar under the bell, all in one panel.

use super::{
    model::{Message, Pane},
    rows::{MORE, PAD, ROW_GAP},
    state::{bar_center_anchor, message},
};
use crate::{Message as ShellMessage, Shell, window_settings};
use enzimos_shell::{
    compositor::{ControlGeometry, PopupPlacement},
    notifications::{model::Notification, preferences::Position},
};
use enzui_widgets::keyed_column::keyed_column;
use iced::{Element, Length, Task, widget::container, window};
use std::sync::Arc;

/// The most messages the pop-ups show at once.
const ROWS: usize = 3;
const SETTLE: std::time::Duration = std::time::Duration::from_millis(400);

impl Shell {
    pub(super) fn pops_from_bell(&self) -> bool {
        self.desired_settings.notifications.position == Position::BarEnd
    }

    /// The messages the panel shows: ringing alarms, then the newest. Under
    /// the pointer nothing moves; newcomers are only counted.
    pub(super) fn popup_entries(&self) -> Vec<Arc<Notification>> {
        let state = &self.notification;
        let waiting = state.toast_entries();
        let held = state.toast.as_ref().is_some_and(|pane| pane.visible)
            && (state.toast_hovered || state.toast_focused);
        if held {
            let kept: Vec<_> = state
                .toast_shown
                .iter()
                .filter_map(|shown| {
                    waiting
                        .iter()
                        .find(|entry| entry.key.id == shown.key.id)
                        .map(|entry| Arc::clone(entry))
                })
                .collect();
            let rings = waiting
                .iter()
                .any(|entry| entry.is_ringing() && !kept.iter().any(|k| k.key.id == entry.key.id));
            if !kept.is_empty() && !rings {
                return kept;
            }
        }
        let mut entries: Vec<_> = waiting.into_iter().cloned().collect();
        entries.sort_by_key(|entry| (!entry.is_ringing(), std::cmp::Reverse(entry.key.revision)));
        entries.truncate(ROWS.min(usize::from(
            self.desired_settings.notifications.maximum_toasts,
        )));
        entries
    }

    /// Unread messages that came while the panel was open and have no row.
    fn popup_rest(&self) -> usize {
        let state = &self.notification;
        let (Some(since), Some(snapshot)) = (state.popup_since, &state.snapshot) else {
            return 0;
        };
        snapshot
            .active
            .iter()
            .filter(|entry| {
                entry.unread
                    && !entry.is_ringing()
                    && entry.received_at >= since
                    && snapshot
                        .policy
                        .toast(&entry.origin.principal, entry.draft.urgency)
                    && !state
                        .toast_shown
                        .iter()
                        .any(|shown| shown.key.id == entry.key.id)
            })
            .count()
    }

    fn popup_whole(&self, entry: &Notification) -> bool {
        self.notification.toast_shown.len() == 1 || self.pops_whole(entry)
    }

    fn popup_height(&self) -> f32 {
        let width = self.notification_row_width();
        let shown = &self.notification.toast_shown;
        let rows: f32 = shown
            .iter()
            .map(|entry| {
                if self.popup_whole(entry) {
                    self.whole_height(entry, true, width)
                } else {
                    super::rows::row_height(self.notification_text())
                }
            })
            .sum();
        let more = if self.popup_rest() > 0 {
            MORE + ROW_GAP
        } else {
            0.0
        };
        (2.0 * enzimos_shell::panel_style::INSET - PAD
            + rows
            + shown.len().saturating_sub(1) as f32 * ROW_GAP
            + more)
            .min(800.0)
    }

    pub(super) fn close_popup(&mut self) -> Task<ShellMessage> {
        self.notification.toast_serial = self.notification.toast_serial.wrapping_add(1);
        self.notification.toast_opening = false;
        self.notification
            .clear_toast()
            .map_or_else(Task::none, |pane| window::close(pane.window))
    }

    pub(super) fn refresh_popup(&mut self) -> Task<ShellMessage> {
        if self.notification.blocks_toasts() || self.notification.toasts_paused {
            return self.close_popup();
        }
        let shown = self.popup_entries();
        let state = &mut self.notification;
        if shown.is_empty() {
            // The rows stay drawn while the panel goes back into the bar.
            state.toast_serial = state.toast_serial.wrapping_add(1);
            state.toast_opening = false;
            state.toast_count = 0;
            state.popup_since = None;
            let Some(pane) = state.toast.as_mut() else {
                return Task::none();
            };
            if !pane.started {
                return self.close_popup();
            }
            pane.visible = false;
            state.toast_hovered = false;
            state.sync_hold(false);
            return Task::none();
        }
        let first = shown
            .iter()
            .filter(|entry| !entry.is_ringing())
            .map(|entry| entry.received_at)
            .min();
        state.popup_since = match (state.popup_since, first) {
            (Some(since), Some(first)) => Some(since.min(first)),
            (since, first) => since.or(first),
        };
        state.toast_count = shown.len();
        state.toast_shown = shown;
        state.sync_hold(false);
        if state.toast_opening {
            state.popup_again = true;
            return Task::none();
        }
        let wanted = self.popup_height();
        let state = &mut self.notification;
        if !state.toast_dirty
            && (wanted - state.popup_requested).abs() <= 0.5
            && state.toast.as_ref().is_some_and(|pane| pane.visible)
        {
            return Task::none();
        }
        state.toast_dirty = false;
        state.toast_opening = true;
        state.popup_requested = wanted;
        state.toast_serial = state.toast_serial.wrapping_add(1);
        let serial = state.toast_serial;
        let panel = self.panel;
        let bell = move || enzimos_shell::widget_bounds::bounds(panel, "notifications-trigger");
        let anchored = move |anchor| message(Message::PopupAnchor(serial, anchor));
        bell().then(move |anchor| match anchor {
            Some(anchor) => Task::done(anchored(anchor)),
            // The bar may still be drawing its first frame after sign-in.
            None => Task::perform(tokio::time::sleep(SETTLE), |()| ())
                .then(move |()| bell())
                .then(move |anchor| match anchor {
                    Some(anchor) => Task::done(anchored(anchor)),
                    None => window::size(panel).map(move |size| anchored(bar_center_anchor(size))),
                }),
        })
    }

    pub(super) fn popup_anchored(
        &mut self,
        serial: u64,
        anchor: iced::Rectangle,
    ) -> Task<ShellMessage> {
        if serial != self.notification.toast_serial || !self.notification.toast_opening {
            return Task::none();
        }
        let (left, right) = self.desktop_edges();
        let placement = PopupPlacement {
            bar: self.bar,
            left,
            right,
            metrics: self.metrics,
            anchor: Some(anchor),
            body: iced::Size::new(
                f32::from(self.desired_settings.notifications.width),
                self.notification.popup_requested,
            ),
        };
        let compositor = self.compositor.clone();
        Task::perform(
            async move { compositor.prepare_notification_popup(placement).await },
            move |result| message(Message::PopupPrepared(serial, result)),
        )
    }

    pub(super) fn popup_prepared(
        &mut self,
        serial: u64,
        result: Result<ControlGeometry, String>,
    ) -> Task<ShellMessage> {
        if serial != self.notification.toast_serial || !self.notification.toast_opening {
            return Task::none();
        }
        let geometry = match result {
            Ok(geometry) => geometry,
            Err(error) => {
                self.notification.toast_opening = false;
                self.notification.error = Some(error);
                return Task::none();
            }
        };
        let size = self.popover_window(&geometry);
        let task = if let Some(pane) = self.notification.toast.as_mut() {
            let same = (pane.geometry.height - geometry.height).abs() < 0.5
                && (pane.geometry.width - geometry.width).abs() < 0.5;
            pane.geometry = geometry;
            pane.visible = pane.started;
            if same {
                return self.popup_settled(serial);
            }
            Task::none()
        } else {
            let (id, open) = window::open(window_settings(
                "dev.enzim.NotificationToasts",
                size.width,
                size.height,
            ));
            self.notification.toast = Some(Pane {
                window: id,
                geometry,
                visible: false,
                started: false,
            });
            open.map(ShellMessage::Opened)
        };
        self.notification.popup_settling = Some(size.height);
        Task::batch([
            task,
            Task::perform(tokio::time::sleep(SETTLE), move |()| {
                message(Message::PopupSettled(serial))
            }),
        ])
    }

    /// Placing the panel again before its window has the size it was last
    /// given would leave it off the bar.
    pub(super) fn popup_settled(&mut self, serial: u64) -> Task<ShellMessage> {
        // A window that is still opening takes the size of the latest rule but
        // not its position.
        let open = self
            .notification
            .toast
            .as_ref()
            .is_some_and(|pane| pane.started);
        if serial != self.notification.toast_serial || !self.notification.toast_opening || !open {
            return Task::none();
        }
        self.notification.toast_opening = false;
        self.notification.popup_settling = None;
        if std::mem::take(&mut self.notification.popup_again) || self.notification.toast_dirty {
            self.refresh_popup()
        } else {
            Task::none()
        }
    }

    pub(super) fn popup_resized(&mut self, height: f32) -> Task<ShellMessage> {
        if self
            .notification
            .popup_settling
            .is_some_and(|wanted| (wanted - height).abs() < 1.0)
        {
            self.popup_settled(self.notification.toast_serial)
        } else {
            Task::none()
        }
    }

    pub(super) fn popup_view<'a>(&'a self, pane: &'a Pane) -> Element<'a, ShellMessage> {
        let palette = self.window_tokens(Some(pane.window)).palette;
        let width = self.notification_row_width();
        let mut rows: Vec<(String, Element<'_, ShellMessage>)> = self
            .notification
            .toast_shown
            .iter()
            .map(|entry| {
                (
                    format!("popup:{}:{}", entry.key.epoch, entry.key.id),
                    if self.popup_whole(entry) {
                        self.note_whole(entry, true, width, &palette)
                    } else {
                        self.note_row(entry, true, &palette)
                    },
                )
            })
            .collect();
        let rest = self.popup_rest();
        if rest > 0 {
            rows.push(("more".into(), self.popup_more(rest, &palette)));
        }
        let content = container(keyed_column(rows).spacing(ROW_GAP).width(Length::Fill))
            .padding(self.notification_padding(&pane.geometry))
            .width(Length::Fill)
            .height(Length::Fill);
        crate::region::popup(
            content.into(),
            self.popup(
                pane.window,
                pane.visible,
                pane.geometry.attachment,
                message(Message::Hidden(pane.window)),
            ),
        )
    }
}
