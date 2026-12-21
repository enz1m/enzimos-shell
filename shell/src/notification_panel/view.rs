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
        model::{Archived, Notification},
        presentation::announcement_label,
    },
};
use enzui_widgets::{
    button::{ButtonKind, ButtonSize, enz_button},
    clickable::{ClickableTokens, enz_clickable},
    keyed_column::keyed_column,
    scroll_view::enz_scroll_view,
    section_header::enz_section_header,
    semantics_container::SemanticsContainer,
    status_page::{StatusPageVariant, enz_status_page},
    surface::enz_surface,
    text::enz_text,
    text_field::enz_text_field,
    toggle::enz_toggle,
    toolbar_icon::enz_toolbar_icon,
    view_switcher::{SwitcherPage, enz_view_switcher},
};
use iced::{
    Element, Length,
    widget::{column, container, row},
    window,
};

fn visible_actions(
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
    fn toast_reply_row<'a>(&'a self, entry: &'a Notification) -> Element<'a, ShellMessage> {
        let text = self
            .notification
            .reply
            .as_ref()
            .map_or("", |reply| reply.text.as_str());
        container(self.reply_field(entry.key, Some(entry), text, "notification-toast-reply"))
            .height(enzimos_shell::notifications::card::REPLY_ROW)
            .align_y(iced::Alignment::Center)
            .width(Length::Fill)
            .into()
    }
    fn reply_field<'a>(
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
            .id(format!("{id}-send").into())
            .enabled(
                !pending && entry.is_some() && !text.trim().is_empty() && self.notification.ready(),
            )
            .into_element();
        let cancel = enz_toolbar_icon("x", message(Message::DiscardReply))
            .size(26.0, 15.0)
            .aria_label(tr("shell-cancel-reply"))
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
            vec![vec![self.toast_reply_row(entry)]]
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
    fn historical_card<'a>(
        &'a self,
        entry: &'a Archived,
        palette: &enzui_theme::Palette,
    ) -> Element<'a, ShellMessage> {
        let expanded = self.notification.expanded_history == Some(entry.id);
        let image = entry
            .image
            .as_ref()
            .filter(|_| self.desired_settings.notifications.images);
        let style = self.desired_settings.notifications.style;
        let text = f32::from(self.metrics.text);
        let mut width = f32::from(self.desired_settings.notifications.width);
        if let Some(center) = &self.notification.center {
            let padding =
                center_padding(&center.geometry, self.bar, f32::from(self.metrics.radius));
            width = center.geometry.width - padding.left - padding.right;
        }
        let actions = if expanded
            || historical_body_truncated(style, width, text, &entry.summary, &entry.body, image)
        {
            let details = enz_button(
                if expanded {
                    tr("shell-show-less")
                } else {
                    tr("shell-read-full-message")
                },
                message(Message::HistoricalDetails(entry.id)),
            )
            .kind(ButtonKind::Quiet)
            .size(ButtonSize::Sm)
            .id(format!("historical-details:{}", entry.id).into())
            .into_element();
            vec![vec![details]]
        } else {
            Vec::new()
        };
        let card = enzimos_shell::notifications::card::view(
            enzimos_shell::notifications::card::Card {
                style,
                surface: card::Surface::Inset,
                text,
                radius: f32::from(self.metrics.radius),
                icon: "history",
                app_icon: None,
                source: "",
                time: Some(relative_time(entry.received_ms)),
                summary: &entry.summary,
                body: &entry.body,
                body_lines: if expanded { 0 } else { 4 },
                critical: false,
                unread: false,
                image,
                dismiss: None,
                actions,
                height: None,
                progress: None,
            },
            palette,
        );
        SemanticsContainer::new(
            card,
            enzui_core::live_region::Announcement::Silent.region(announcement_label(
                &entry.source,
                &entry.summary,
                &entry.body,
                expanded,
            )),
        )
        .id(format!("historical-region:{}", entry.id).into())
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
        let history = self.notification.history;
        let dnd = self.desired_settings.notifications.policy.dnd;
        let header = row![
            enz_text(enzimos_shell::i18n::tr("shell-notifications"))
                .size_px(enzimos_shell::panel_style::title_px(f32::from(
                    self.metrics.text
                )))
                .weight_rung(enzui_theme::WeightRung::Semibold)
                .into_element(),
            iced::widget::space().width(Length::Fill),
            enzui_widgets::tooltip::enz_tooltip(
                enz_toggle(dnd, "", |value| message(Message::Dnd(value)))
                    .aria_label(enzimos_shell::i18n::current().text("shell-do-not-disturb"))
                    .thumb_icon("bell-off")
                    .id("notification-dnd".into())
                    .into_element(),
                enzimos_shell::i18n::current().text("shell-do-not-disturb"),
                iced::widget::tooltip::Position::Bottom,
            ),
        ]
        .spacing(12)
        .height(HEADER)
        .align_y(iced::Alignment::Center);
        let tabs = enz_view_switcher(
            vec![
                SwitcherPage::new("current", enzimos_shell::i18n::tr("shell-current")),
                SwitcherPage::new("history", enzimos_shell::i18n::tr("shell-history-2")),
            ],
            usize::from(history),
            |index| message(Message::History(index == 1)),
        )
        .stretch(true)
        .selection_indicator(enzui_widgets::view_switcher::TabSelectionStyle::TranslucentAccent)
        .aria_label(tr("shell-notification-view"))
        .tab_id_prefix("notification-view")
        .into_element();
        let current = if history {
            Vec::new()
        } else {
            self.notification.current_entries()
        };
        let archive = if history {
            self.notification.history_entries()
        } else {
            Vec::new()
        };
        let total = if history {
            archive.len()
        } else {
            current.len()
        };
        let page = self.notification.page.min(total.saturating_sub(1) / 12);
        let palette = self
            .window_tokens(self.notification.center.as_ref().map(|pane| pane.window))
            .palette;
        let mut cards = Vec::new();
        let mut group = None;
        if history {
            for entry in archive.iter().skip(page * 12).take(12) {
                if group != Some(&entry.principal) {
                    group = Some(&entry.principal);
                    let count = archive
                        .iter()
                        .filter(|other| other.principal == entry.principal)
                        .count();
                    cards.push((
                        format!("group:{}", entry.principal),
                        enz_section_header(format!("{} · {count}", entry.source))
                            .heading_level(2)
                            .into_element(),
                    ));
                }
                cards.push((
                    format!("historical:{}", entry.id),
                    self.historical_card(entry, &palette),
                ));
            }
        } else {
            for entry in current.iter().skip(page * 12).take(12) {
                let count = current
                    .iter()
                    .filter(|other| other.origin.principal == entry.origin.principal)
                    .count();
                if group != Some(&entry.origin.principal) && count > 1 {
                    group = Some(&entry.origin.principal);
                    cards.push((
                        format!("group:{}", entry.origin.principal),
                        enz_section_header(format!("{} · {count}", entry.origin.label))
                            .heading_level(2)
                            .into_element(),
                    ));
                }
                cards.push((
                    key_id(entry.key),
                    self.notification_card(entry, card::Surface::Inset, count == 1, &palette),
                ));
            }
        }
        let list = if cards.is_empty() {
            let (title, description, icon) = if history
                && !self.notification.history_query.trim().is_empty()
            {
                (
                    tr("shell-no-matches"),
                    tr("shell-try-another-source-title-or-message"),
                    "search",
                )
            } else if history && !self.desired_settings.notifications.policy.history {
                (
                    tr("shell-history-is-off"),
                    tr("shell-enable-saved-history-in-notification-settings-to-keep-past-messages"),
                    "history",
                )
            } else if history {
                (
                    tr("shell-no-saved-notifications"),
                    tr("shell-past-notifications-will-appear-here-while-history-is-enabled"),
                    "history",
                )
            } else {
                (
                    tr("shell-you-re-all-caught-up"),
                    tr("shell-new-notifications-will-appear-here"),
                    "bell",
                )
            };
            container(
                enz_status_page(title)
                    .description(description)
                    .icon(icon)
                    .variant(StatusPageVariant::Inline)
                    .compact(true)
                    .into_element(),
            )
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into()
        } else {
            enz_scroll_view(keyed_column(cards).spacing(12.0).width(Length::Fill))
                .height(Length::Fill)
                .width(Length::Fill)
                .id("notification-list".into())
                .scrollbar_tokens(self.tokens().scrollbar)
                .into_element()
        };
        let mut regions = vec![("header".into(), header.into()), ("tabs".into(), tabs)];
        if history
            && (self.desired_settings.notifications.policy.history
                || !self.notification.history_entries().is_empty()
                || !self.notification.history_query.trim().is_empty())
        {
            regions.push((
                "history-search".into(),
                enzui_widgets::search_field::enz_search_field(
                    &self.notification.history_query,
                    |query| message(Message::HistoryQuery(query)),
                )
                .placeholder(tr("shell-search-source-title-or-message"))
                .id("notification-history-search")
                .radius(SEARCH_HEIGHT / 2.0)
                .width(Length::Fill)
                .focus_on_mount(true)
                .into_element(),
            ));
        }
        if let Some(error) = &self.notification.error {
            regions.push((
                "error".into(),
                enz_text(error.clone())
                    .size(enzui_widgets::text::TextSize::Footnote)
                    .color(self.tokens().palette.danger)
                    .wrap(true)
                    .into_element(),
            ));
        }
        if let Some(error) = &self.notification.shortcut_error {
            regions.push((
                "shortcut-error".into(),
                enz_text(tr!("shell-shortcut", "arg0" => error.clone()))
                    .wrap(true)
                    .into_element(),
            ));
        }
        if let Some(error) = &self.notification.storage_error {
            regions.push((
                "storage-error".into(),
                enz_text(tr!("shell-history", "arg0" => error.clone()))
                    .wrap(true)
                    .into_element(),
            ));
        }
        if !self.notification.ready() {
            regions.push((
                "retry".into(),
                enz_button(
                    tr("shell-start-notification-service"),
                    message(Message::Retry),
                )
                .id("notification-retry".into())
                .into_element(),
            ));
        }
        let can_clear = history
            && self
                .notification
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| !snapshot.history.is_empty());
        let clear = if history {
            can_clear.then(|| {
                enz_button(
                    tr("shell-clear-all-history"),
                    message(Message::ClearHistory),
                )
                .kind(ButtonKind::QuietDestructive)
                .size(enzui_widgets::button::ButtonSize::Sm)
                .id("notification-clear-history".into())
                .into_element()
            })
        } else {
            (!current.is_empty()).then(|| {
                enz_button(tr("shell-clear-all"), message(Message::DismissAll))
                    .kind(ButtonKind::Quiet)
                    .size(enzui_widgets::button::ButtonSize::Sm)
                    .id("notification-clear-all".into())
                    .into_element()
            })
        };
        let list = match clear {
            Some(clear) => column![
                row![iced::widget::space().width(Length::Fill), clear]
                    .height(CLEAR_ROW)
                    .align_y(iced::Alignment::Center),
                list
            ]
            .spacing(CLEAR_GAP)
            .height(Length::Fill)
            .into(),
            None => list,
        };
        regions.push(("list".into(), list));
        let mut footer = row![].spacing(6).align_y(iced::Alignment::Center);
        if total > 12 {
            footer = footer
                .push(
                    enz_button(
                        tr("shell-previous"),
                        message(Message::Page(page.saturating_sub(1))),
                    )
                    .id("notification-previous-page".into())
                    .enabled(page > 0)
                    .kind(ButtonKind::Quiet)
                    .into_element(),
                )
                .push(enz_text(format!("{} / {}", page + 1, total.div_ceil(12))).into_element())
                .push(
                    enz_button(tr("shell-next"), message(Message::Page(page + 1)))
                        .id("notification-next-page".into())
                        .enabled((page + 1) * 12 < total)
                        .kind(ButtonKind::Quiet)
                        .into_element(),
                );
        }
        if total > 12 {
            regions.push(("footer".into(), footer.into()));
        }
        if let Some(reply) = &self.notification.reply {
            regions.push((
                "reply".into(),
                self.reply_field(
                    reply.key,
                    self.notification.current(reply.key).map(|entry| &**entry),
                    &reply.text,
                    "notification-reply",
                ),
            ));
        }
        container(
            keyed_column(regions)
                .spacing(REGION_GAP)
                .height(Length::Fill)
                .width(Length::Fill),
        )
        .padding(center_padding(
            geometry,
            self.bar,
            f32::from(self.metrics.radius),
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }
}

// The center's fixed rows, shared with the height its window is opened at.
pub(super) const HEADER: f32 = 32.0;
pub(super) const TABS: f32 = 36.0;
pub(super) const REGION_GAP: f32 = enzimos_shell::panel_style::GAP;
pub(super) const CLEAR_ROW: f32 = 26.0;
pub(super) const CLEAR_GAP: f32 = 6.0;
const SEARCH_HEIGHT: f32 = 36.0;
/// Everything in the center but its list, with the padding inside the panel.
pub(super) const CENTER_CHROME: f32 = 2.0 * enzimos_shell::panel_style::INSET
    + HEADER
    + REGION_GAP
    + TABS
    + REGION_GAP
    + CLEAR_ROW
    + CLEAR_GAP;

// "now", "5 min", "3 h" or "2 d" since `received_ms` (Unix milliseconds).
fn relative_time(received_ms: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(received_ms, |elapsed| elapsed.as_millis() as u64);
    relative_minutes(now.saturating_sub(received_ms) / 60_000)
}

fn relative_minutes(minutes: u64) -> String {
    match minutes {
        0 => tr("shell-now").into(),
        1..=59 => tr!("shell-min-3", "arg0" => format!("{:}", minutes)),
        60..=1439 => format!("{} h", minutes / 60),
        _ => format!("{} d", minutes / 1440),
    }
}

fn historical_body_truncated(
    style: enzimos_shell::notifications::preferences::Style,
    width: f32,
    text: f32,
    summary: &str,
    body: &str,
    image: Option<&enzimos_shell::notifications::payload::Image>,
) -> bool {
    card::height(&card::Extent {
        style,
        width,
        text,
        summary,
        body,
        body_lines: 0,
        image,
        action_rows: 0,
        reply: false,
        progress: false,
    }) > card::height(&card::Extent {
        style,
        width,
        text,
        summary,
        body,
        body_lines: 4,
        image,
        action_rows: 0,
        reply: false,
        progress: false,
    })
}

#[cfg(test)]
mod historical_truncation_tests {
    use super::historical_body_truncated;
    use enzimos_shell::notifications::preferences::Style;

    #[test]
    fn one_line_history_notification_is_not_truncated() {
        assert!(!historical_body_truncated(
            enzimos_shell::notifications::preferences::Style::Standard,
            340.0,
            13.0,
            "Reminder",
            "Short one-line notification body.",
            None,
        ));
    }

    #[test]
    fn multi_line_history_notification_is_truncated() {
        let long = "Line 1
Line 2
Line 3
Line 4
Line 5
Line 6";
        assert!(historical_body_truncated(
            enzimos_shell::notifications::preferences::Style::Standard,
            340.0,
            13.0,
            "Reminder",
            long,
            None,
        ));
    }
}
