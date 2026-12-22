use super::model::Content;
use super::{
    model::Message,
    state::{center_padding, key_id, message},
};
use crate::{Message as ShellMessage, Shell, region};
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzimos_shell::{
    compositor::ControlGeometry,
    notifications::{
        card,
        model::Notification,
        presentation::announcement_label,
    },
};
use enzui_widgets::{
    button::{ButtonKind, ButtonSize, enz_button},
    clickable::{ClickableTokens, enz_clickable},
    keyed_column::keyed_column,
    semantics_container::SemanticsContainer,
    surface::enz_surface,
    text_field::enz_text_field,
    toolbar_icon::enz_toolbar_icon,
};
use iced::{
    Element, Length,
    widget::{container, row},
    window,
};

pub(super) fn visible_actions(
    entry: &Notification,
    toast: bool,
) -> impl Iterator<Item = &enzimos_shell::notifications::payload::Action> {
    entry
        .draft
        .actions
        .iter()
        .filter(|action| action.key != "inline-reply" && action.key != "default")
        .take(if toast { 3 } else { 8 })
}

impl Shell {
    pub(crate) fn notification_view(&self, id: window::Id) -> Option<Element<'_, ShellMessage>> {
        if let Some(pane) = self
            .notification
            .center
            .as_ref()
            .filter(|pane| pane.window == id)
        {
            return Some(region::popup(
                self.notification_center_view(&pane.geometry),
                self.popup(
                    id,
                    pane.visible,
                    pane.geometry.attachment,
                    message(Message::Hidden(id)),
                ),
            ));
        }
        if self.notification.bell
            && let Some(pane) = self
                .notification
                .toast
                .as_ref()
                .filter(|pane| pane.window == id)
        {
            return Some(self.popup_view(pane));
        }
        if self
            .notification
            .toast
            .as_ref()
            .is_some_and(|pane| pane.window == id)
        {
            let input = self.surface_inputs.get(&id).cloned();
            let glass = self.glass_style(id).filter(|_| {
                input
                    .as_ref()
                    .is_some_and(enzimos_shell::surface_input::SurfaceInput::glass_supported)
            });
            let lower = self
                .desired_settings
                .notifications
                .position
                .is_bottom(self.bar);
            let tokens = self.tokens();
            let tint = if glass.is_some() {
                self.glass_tint(id, tokens.palette.surface)
            } else {
                tokens.palette.surface
            };
            let radius = f32::from(self.metrics.radius);
            let shadow = enzimos_shell::reveal::glass_shadow(self.panel_shadow().level, tint, lower);
            let surface = card::Surface::Panel {
                tint,
                shadow,
                glass: glass.is_some(),
            };
            let palette = self.window_tokens(Some(id)).palette;
            let shown = self.notification.toast_display();
            let several = shown.len() >= 2;
            let last = shown.len().saturating_sub(1);
            let rows = shown
                .iter()
                .enumerate()
                .filter_map(|(index, entry)| {
                    // Built from the snapshot when current, else the copy kept while leaving.
                    let entry = self
                        .notification
                        .toast_shown
                        .iter()
                        .find(|kept| kept.key == entry.key)
                        .filter(|_| {
                            self.notification
                                .toast_leaving
                                .contains_key(&(entry.key.epoch, entry.key.id))
                        })
                        .or_else(|| {
                            self.notification
                                .toast_entries()
                                .into_iter()
                                .find(|current| current.key == entry.key)
                        })?;
                    // Each card carries the gap below it, so a leaving card closes up
                    // completely; a lone card has nothing below it.
                    let gap = if several || index < last {
                        enzimos_shell::notifications::card::STACK_GAP
                    } else {
                        0.0
                    };
                    Some((
                        key_id(entry.key),
                        self.notification_toast(entry, surface, &palette, gap),
                    ))
                })
                .collect();
            let (opacity, _) = self
                .notification
                .dismiss_all_opacity(std::time::Instant::now(), self.toast_timing());
            let mut rows: Vec<(String, Element<'_, ShellMessage>)> = rows;
            if several {
                rows.push(("dismiss-all".into(), self.dismiss_all_toasts(opacity)));
            }
            let content = keyed_column(rows).width(Length::Fill);
            let look = glass.map(|style| enzimos_shell::glass_rows::Look {
                tokens: enzimos_shell::reveal::glass_tokens(style, tokens.motion.reduced_motion),
                tint,
                radius,
                inset_left: 0.0,
                shadow,
            });
            let button = enzimos_shell::notifications::card::DISMISS_ALL_ROW
                - enzimos_shell::notifications::card::STACK_GAP;
            // A faded-out button takes no input; its row stays for the layout.
            let trailing = if several {
                Some(if opacity >= 0.5 { button } else { 0.0 })
            } else {
                None
            };
            let content = if several && opacity < 0.5 {
                enzimos_shell::glass_rows::glass_rows_input_without_last(content.into(), input, look)
            } else {
                enzimos_shell::glass_rows::glass_rows_input(content.into(), input, look, trailing)
            };
            use enzimos_shell::notifications::preferences::Position;
            let content: Element<'_, ShellMessage> = container(content)
                .height(Length::Fill)
                .align_y(if lower {
                    iced::alignment::Vertical::Bottom
                } else {
                    iced::alignment::Vertical::Top
                })
                .into();
            let margin = enzimos_shell::notifications::card::SHADOW_MARGIN;
            let inner = margin + self.notification.toast_overshoot;
            let edge = self.notification.toast_edge_margin;
            let start = matches!(
                self.desired_settings.notifications.position,
                Position::TopLeft | Position::BottomLeft
            );
            return Some(
                container(content)
                    .padding(iced::Padding {
                        top: margin,
                        bottom: margin,
                        left: if start { edge } else { inner },
                        right: if start { inner } else { edge },
                    })
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(move |_| container::Style {
                        background: None,
                        ..Default::default()
                    })
                    .into(),
            );
        }
        None
    }
    // Open occupied rows before sliding new toast cards in from the screen edge.
    fn notification_toast<'a>(
        &'a self,
        entry: &'a Notification,
        surface: card::Surface,
        palette: &enzui_theme::Palette,
        gap: f32,
    ) -> Element<'a, ShellMessage> {
        use enzimos_shell::notifications::preferences::Position;
        let from_left = matches!(
            self.desired_settings.notifications.position,
            Position::TopLeft | Position::BottomLeft
        );
        let travel = f32::from(self.desired_settings.notifications.width)
            + 2.0 * enzimos_shell::notifications::card::SHADOW_MARGIN;
        let timing = self.toast_timing();
        let (open, progress) = match self
            .notification
            .revealed
            .get(&(entry.key.epoch, entry.key.id))
        {
            _ if timing.reduced => (1.0, 1.0),
            Some((at, push)) => timing.entrance(at.elapsed(), *push),
            None => (
                if self.notification.shown_revealed() {
                    0.0
                } else {
                    1.0
                },
                0.0,
            ),
        };
        let mut dx = travel * (1.0 - progress) * if from_left { -1.0 } else { 1.0 };
        let mut open = open;
        if let Some(at) = self
            .notification
            .toast_leaving
            .get(&(entry.key.epoch, entry.key.id))
        {
            let t =
                1.0 - (1.0 - super::motion::Timing::progress(at.elapsed(), timing.leave)).powi(3);
            dx = travel * t * if from_left { -1.0 } else { 1.0 };
            open = 1.0 - t;
        }
        let card = self.notification_card(entry, surface, true, palette);
        enzimos_shell::glass_rows::shifted_with_gap(card, dx, open, gap)
    }
    pub(super) fn toast_reply_row<'a>(
        &'a self,
        entry: &'a Notification,
        popup: bool,
    ) -> Element<'a, ShellMessage> {
        let text = self
            .notification
            .reply
            .as_ref()
            .map_or("", |reply| reply.text.as_str());
        container(self.reply_field(entry.key, Some(entry), text, if popup { "notification-toast-reply" } else { "notification-reply" }))
            .height(enzimos_shell::notifications::card::REPLY_ROW)
            .align_y(iced::Alignment::Center)
            .width(Length::Fill)
            .into()
    }
    pub(super) fn reply_field<'a>(
        &'a self,
        key: enzimos_shell::notifications::model::Key,
        entry: Option<&'a Notification>,
        text: &'a str,
        id: &'static str,
    ) -> Element<'a, ShellMessage> {
        let pending = self.notification.action_pending(&key);
        let options = entry.and_then(|entry| entry.draft.reply.as_ref());
        let send = enz_toolbar_icon("send", message(Message::SendReply(key)))
            .size(26.0, 15.0)
            .aria_label(options.map_or_else(
                || enzimos_shell::i18n::tr("shell-send"),
                |o| o.submit.as_str(),
            ))
            .tooltip("")
            .id(format!("{id}-send").into())
            .enabled(
                !pending && entry.is_some() && !text.trim().is_empty() && self.notification.ready(),
            )
            .into_element();
        let cancel = enz_toolbar_icon("x", message(Message::DiscardReply))
            .size(26.0, 15.0)
            .aria_label(tr("shell-cancel-reply"))
            .tooltip("")
            .id(format!("{id}-cancel").into())
            .enabled(!pending)
            .into_element();
        enz_text_field(
            "",
            options.map_or_else(
                || {
                    enzimos_shell::i18n::current().text(if entry.is_some() {
                        "shell-reply-2"
                    } else {
                        "shell-notification-changed-draft-retained"
                    })
                },
                |o| o.placeholder.clone(),
            ),
            text,
            move |value| message(Message::EditReply(key, value)),
        )
        .aria_label(enzimos_shell::i18n::tr("shell-reply"))
        .id(id.into())
        .radius(enzimos_shell::notifications::card::REPLY_ROW / 2.0)
        .trailing(
            row![send, cancel]
                .spacing(2)
                .align_y(iced::Alignment::Center),
        )
        .enabled(!pending)
        .on_submit(message(Message::SendReply(key)))
        .into_element()
    }
    fn dismiss_all_toasts(&self, opacity: f32) -> Element<'_, ShellMessage> {
        let palette = self.tokens().palette;
        let size = enzimos_shell::notifications::card::DISMISS_ALL_ROW
            - enzimos_shell::notifications::card::STACK_GAP;
        let fade = move |c: iced::Color| iced::Color {
            a: c.a * opacity,
            ..c
        };
        let face = container(
            enzui_widgets::icon::enz_icon("brush-cleaning")
                .size(16.0)
                .tint(fade(palette.text))
                .into_element(),
        )
        .center_x(size)
        .center_y(size)
        .style(move |_| container::Style {
            background: Some(
                fade(iced::Color {
                    a: 0.55,
                    ..palette.surface
                })
                .into(),
            ),
            border: iced::Border {
                radius: (size / 2.0).into(),
                ..Default::default()
            },
            shadow: iced::Shadow {
                color: fade(palette.shadow),
                offset: iced::Vector::new(0.0, 2.0),
                blur_radius: 8.0,
            },
            ..Default::default()
        });
        // Its hover and focus marks follow the disc, not a box around it.
        let button = enzui_widgets::clickable::enz_clickable(face, message(Message::HideToasts))
            .padding(0)
            .radius(size / 2.0)
            .min_hit(size)
            .width(size)
            .height(size)
            .enabled(opacity >= 0.5)
            .aria_label(tr("shell-dismiss-all-notifications"))
            .id("notification-toasts-dismiss-all".into())
            .into_element();
        let button = enzui_widgets::tooltip::enz_tooltip(
            button,
            tr("shell-dismiss-all-notifications"),
            iced::widget::tooltip::Position::Top,
        );
        container(button).center_x(Length::Fill).into()
    }
    fn toast_body_lines(&self, toast: bool, expanded: bool) -> usize {
        let style = self.desired_settings.notifications.style;
        if expanded {
            0
        } else if toast {
            style.toast_lines()
        } else {
            style.toast_lines() + 1
        }
    }
    pub(super) fn toast_replying(&self, key: enzimos_shell::notifications::model::Key) -> bool {
        !self.notification.blocks_toasts()
            && self
                .notification
                .reply
                .as_ref()
                .is_some_and(|reply| reply.key == key)
    }
    pub(super) fn notification_card_height(&self, entry: &Notification) -> f32 {
        let style = self.desired_settings.notifications.style;
        let width = f32::from(self.desired_settings.notifications.width);
        let labels = visible_actions(entry, true)
            .map(|action| (action.label.as_str(), ()))
            .chain(entry.draft.reply.as_ref().map(|_| (tr("shell-reply"), ())));
        card::height(&card::Extent {
            style,
            width,
            text: f32::from(self.metrics.text),
            summary: &entry.draft.summary,
            body: &entry.draft.body,
            body_lines: self.toast_body_lines(true, false),
            image: entry
                .draft
                .image
                .as_ref()
                .filter(|_| self.desired_settings.notifications.images),
            action_rows: card::action_rows(style, width, labels).len(),
            reply: self.toast_replying(entry.key),
            progress: entry.draft.value.is_some(),
        })
    }
    pub(super) fn notification_card<'a>(
        &'a self,
        entry: &'a Notification,
        surface: card::Surface,
        named: bool,
        palette: &enzui_theme::Palette,
    ) -> Element<'a, ShellMessage> {
        let toast = matches!(surface, card::Surface::Panel { .. });
        let key = entry.key;
        let identifier = key_id(key);
        let pending = self.notification.action_pending(&key);
        let draft = self
            .notification
            .reply
            .as_ref()
            .is_some_and(|reply| reply.key == key && !reply.text.is_empty());
        let expanded = !toast && self.notification.expanded == Some(key);
        let mut actions = Vec::new();
        for action in visible_actions(entry, toast) {
            actions.push((
                action.label.as_str(),
                enz_button(
                    action.label.clone(),
                    message(Message::Invoke(key, action.key.clone())),
                )
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .width(Length::Fill)
                .id(format!("{identifier}:action:{}", action.key).into())
                .enabled(!pending && !draft && self.notification.ready())
                .into_element(),
            ));
        }
        if entry.draft.reply.is_some() {
            actions.push((
                tr("shell-reply"),
                enz_button(tr("shell-reply"), message(Message::Reply(key)))
                    .kind(ButtonKind::Secondary)
                    .size(ButtonSize::Sm)
                    .width(Length::Fill)
                    .id(format!("{identifier}:reply").into())
                    .enabled(!pending && self.notification.ready())
                    .into_element(),
            ));
        }
        let text = f32::from(self.metrics.text);
        let style = self.desired_settings.notifications.style;
        let mut width = f32::from(self.desired_settings.notifications.width);
        if !toast && let Some(center) = &self.notification.center {
            let padding =
                center_padding(&center.geometry, self.bar, f32::from(self.metrics.radius));
            width = center.geometry.width - padding.left - padding.right;
        }
        let long = !toast
            && card::height(&card::Extent {
                style,
                width,
                text,
                summary: &entry.draft.summary,
                body: &entry.draft.body,
                body_lines: 0,
                image: None,
                action_rows: 0,
                reply: false,
                progress: false,
            }) > card::height(&card::Extent {
                style,
                width,
                text,
                summary: &entry.draft.summary,
                body: &entry.draft.body,
                body_lines: self.toast_body_lines(false, false),
                image: None,
                action_rows: 0,
                reply: false,
                progress: false,
            });
        if long {
            let label = if expanded {
                tr("shell-show-less")
            } else {
                tr("shell-show-more")
            };
            actions.insert(
                0,
                (
                    label,
                    enz_button(label, message(Message::Expand(key)))
                        .kind(ButtonKind::Quiet)
                        .size(ButtonSize::Sm)
                        .width(Length::Fill)
                        .id(format!("{identifier}:details").into())
                        .into_element(),
                ),
            );
        }
        let actions = if toast && self.toast_replying(key) {
            vec![vec![self.toast_reply_row(entry, true)]]
        } else {
            card::action_rows(style, width, actions)
        };
        let image = entry
            .draft
            .image
            .as_ref()
            .filter(|_| self.desired_settings.notifications.images);
        let activatable = !(entry.origin.is_internal() && !entry.draft.permits_action("default"));
        // An activatable card is clipped to its focus target, so its fill and
        // shadow are painted outside the clip and beneath the focus ring.
        let build = if activatable {
            card::view_bare
        } else {
            card::view
        };
        let card = build(
            card::Card {
                style,
                surface,
                text,
                radius: f32::from(self.metrics.radius),
                icon: &entry.origin.icon,
                app_icon: entry.origin.app_icon.as_deref(),
                source: if named { &entry.origin.label } else { "" },
                time: Some(relative_minutes(entry.received_at.elapsed().as_secs() / 60)),
                summary: &entry.draft.summary,
                body: if toast || expanded {
                    &entry.draft.body
                } else {
                    entry
                        .draft
                        .body
                        .get(
                            ..entry
                                .draft
                                .body
                                .char_indices()
                                .nth(400)
                                .map_or(entry.draft.body.len(), |(at, _)| at),
                        )
                        .unwrap_or(&entry.draft.body)
                },
                body_lines: self.toast_body_lines(toast, expanded),
                critical: entry.draft.urgency
                    == enzimos_shell::notifications::payload::Urgency::Critical,
                unread: !toast && entry.unread,
                image,
                dismiss: Some(
                    enz_toolbar_icon("x", message(Message::Dismiss(key)))
                        .size(22.0, 14.0)
                        .aria_label(tr("shell-dismiss-notification"))
                        .tooltip("")
                        .id(format!("{identifier}:dismiss").into())
                        .enabled(!pending && !draft)
                        .into_element(),
                ),
                actions,
                height: toast.then(|| self.notification_card_height(entry)),
                progress: entry.draft.value,
            },
            palette,
        );
        let card: Element<'_, ShellMessage> = if !activatable {
            card
        } else {
            let name = if entry.draft.summary.is_empty() {
                &entry.origin.label
            } else {
                &entry.draft.summary
            };
            let clickable = enz_clickable(card, message(Message::Activate(key)))
                .aria_label(name.clone())
                .description(tr("shell-open"))
                .id(format!("{identifier}:open").into())
                .radius(f32::from(self.metrics.radius))
                .min_hit(0.0)
                .tokens(ClickableTokens {
                    hover_overlay: iced::Color::TRANSPARENT,
                    pressed_overlay: iced::Color::TRANSPARENT,
                    ..ClickableTokens::from_palette(palette)
                })
                .width(Length::Fill)
                .into_element();
            let (fill, shadow) = card::chrome(surface, palette);
            enz_surface(clickable)
                .radius(f32::from(self.metrics.radius))
                .fill(fill)
                .shadow_resolved(move |_| shadow)
                .width(Length::Fill)
                .clip(false)
                .into()
        };
        let announcement = if toast {
            self.notification
                .arrivals
                .announcement(key, entry.draft.urgency)
        } else {
            enzui_core::live_region::Announcement::Silent
        };
        SemanticsContainer::new(
            card,
            announcement.region(announcement_label(
                &entry.origin.label,
                &entry.draft.summary,
                &entry.draft.body,
                expanded,
            )),
        )
        .id(format!("{identifier}:region").into())
        .into()
    }
    pub(super) fn notification_center_view(
        &self,
        geometry: &ControlGeometry,
    ) -> Element<'_, ShellMessage> {
        if self.notification.content == Content::Activity {
            return container(self.activity_view())
                .padding(center_padding(
                    geometry,
                    self.bar,
                    f32::from(self.metrics.radius),
                ))
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }
        if self.notification.content == Content::Calendar {
            return container(self.clock_view())
                .padding(center_padding(
                    geometry,
                    self.bar,
                    f32::from(self.metrics.radius),
                ))
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }
        self.notification_list_view(geometry)
    }
}

// "now", "5 min", "3 h" or "2 d" since `received_ms` (Unix milliseconds).
pub(super) fn relative_time(received_ms: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(received_ms, |elapsed| elapsed.as_millis() as u64);
    relative_minutes(now.saturating_sub(received_ms) / 60_000)
}

pub(super) fn relative_minutes(minutes: u64) -> String {
    match minutes {
        0 => tr("shell-now").into(),
        1..=59 => tr!("shell-min-3", "arg0" => format!("{:}", minutes)),
        60..=1439 => format!("{} h", minutes / 60),
        _ => format!("{} d", minutes / 1440),
    }
}
