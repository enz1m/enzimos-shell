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

    fn popup_needs_action(&self) -> bool {
        self.notification.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot.active.iter().any(|entry| {
                (entry.is_ringing() || entry.draft.on_call)
                    && entry.unread
                    && entry.toast.visible(std::time::Instant::now())
            })
        })
    }

    fn popup_covered(&self, popup: &ControlGeometry) -> bool {
        if self.popup_needs_action() {
            return false;
        }
        let Some(bounds) = popup.panel_bounds() else {
            return false;
        };
        let overlaps = |panel: &ControlGeometry| {
            panel.output == popup.output
                && panel
                    .panel_bounds()
                    .is_some_and(|rect| rect.intersects(&bounds))
        };
        (self.control_requested || self.control_visible || self.control_closing)
            && self.control_geometry.as_ref().is_some_and(overlaps)
            || self
                .plugin
                .pane
                .as_ref()
                .is_some_and(|pane| overlaps(&pane.geometry))
            || self
                .notification
                .center
                .as_ref()
                .is_some_and(|pane| overlaps(&pane.geometry))
            || self.launcher_geometry.as_ref().is_some_and(overlaps)
            || self.overview_prepared.as_ref().is_some_and(overlaps)
            || self
                .assistant_popup_bounds()
                .is_some_and(|(output, panel, transient)| {
                    transient && output == popup.output && panel.intersects(&bounds)
                })
    }

    pub(crate) fn sync_popup_coverage(&mut self) -> Task<ShellMessage> {
        // A ringing alert must keep its controls accessible even when a
        // short-lived panel occupies the corner.
        let urgent = self.popup_needs_action();
        let transient = (self.control_requested || self.control_visible || self.control_closing)
            .then_some(self.control_geometry.as_ref())
            .flatten()
            .or_else(|| self.plugin.pane.as_ref().map(|pane| &pane.geometry))
            .or_else(|| self.notification.center.as_ref().map(|pane| &pane.geometry));
        let obstacle = transient
            .filter(|_| urgent)
            .and_then(|panel| Some((panel.output.as_str(), panel.panel_bounds()?)))
            .or_else(|| {
                self.assistant_popup_bounds()
                    .and_then(|(output, panel, transient)| {
                        (urgent || !transient).then_some((output, panel))
                    })
            });
        if self
            .notification
            .popup_obstacle
            .as_ref()
            .map(|(output, panel)| (output.as_str(), *panel))
            != obstacle
        {
            self.notification.popup_obstacle =
                obstacle.map(|(output, panel)| (output.to_owned(), panel));
            if self.notification.toast.is_some() || self.notification.toast_opening {
                self.notification.toast_dirty = true;
                return self.refresh_popup();
            }
        }
        if let Some(pane) = &self.notification.toast {
            if self.popup_covered(&pane.geometry) {
                self.notification.covered_popup = Some(pane.geometry.clone());
                return self.close_popup();
            }
        } else if let Some(geometry) = &self.notification.covered_popup
            && !self.popup_covered(geometry)
        {
            self.notification.covered_popup = None;
            return self.notification_refresh_toasts();
        }
        Task::none()
    }

    pub(crate) fn close_popup(&mut self) -> Task<ShellMessage> {
        self.notification.toast_serial = self.notification.toast_serial.wrapping_add(1);
        self.notification.toast_opening = false;
        self.notification
            .clear_toast()
            .map_or_else(Task::none, |pane| {
                if let Some(input) = self.surface_inputs.get(&pane.window) {
                    input.finish_hidden();
                }
                self.finish_panel_close(pane.window)
            })
    }

    pub(super) fn refresh_popup(&mut self) -> Task<ShellMessage> {
        if self.notification.blocks_toasts() || self.notification.toasts_paused {
            return self.close_popup();
        }
        if self.notification.covered_popup.is_some()
            && !self.notification.toast_dirty
            && !self.popup_needs_action()
        {
            return Task::none();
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
        if self.desired_settings.notifications.position != Position::UnderBell {
            return self.popup_anchored(serial, None);
        }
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
        anchor: Option<iced::Rectangle>,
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
            anchor,
            body: iced::Size::new(self.notification_width(), self.notification.popup_requested),
        };
        let compositor = self.compositor.clone();
        let position = self.desired_settings.notifications.position;
        let obstacle = self.notification.popup_obstacle.clone();
        let output = self
            .notification
            .toast
            .as_ref()
            .map(|pane| pane.geometry.output.clone());
        Task::perform(
            async move {
                compositor
                    .prepare_notification_popup(placement, position, output.as_deref(), obstacle)
                    .await
            },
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
        if self.popup_covered(&geometry) {
            self.notification.covered_popup = Some(geometry);
            return self.close_popup();
        }
        self.notification.covered_popup = None;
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
            open.map(|id| message(Message::ToastOpened(id)))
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
        let edge = self.desired_settings.notifications.position.edge(self.bar);
        let content = container(keyed_column(rows).spacing(ROW_GAP).width(Length::Fill))
            .padding(self.notification_padding(&pane.geometry, edge))
            .width(Length::Fill)
            .height(Length::Fill);
        crate::region::popup(
            content.into(),
            crate::region::Popup {
                bottom: edge == enzimos_shell::settings::BarEdge::Bottom,
                ..self.popup(
                    pane.window,
                    pane.visible,
                    pane.geometry.attachment,
                    message(Message::Hidden(pane.window)),
                )
            },
        )
    }
}

#[test]
fn control_center_covers_only_its_own_output() {
    let mut shell = crate::shell_tests::controls_shell();
    let mut popup = ControlGeometry {
        panel_origin: Some(iced::Point::new(700., 50.)),
        width: 340.,
        height: 110.,
        output: "left".into(),
        attachment: Default::default(),
    };
    shell.control_geometry = Some(popup.clone());
    shell.control_visible = true;
    assert!(shell.popup_covered(&popup));
    popup.output = "right".into();
    assert!(!shell.popup_covered(&popup));
}
