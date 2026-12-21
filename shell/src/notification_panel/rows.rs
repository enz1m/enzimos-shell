//! The rows that pop-ups under the bell and the open list share.

use super::{
    model::Message,
    state::{key_id, message},
};
use crate::{Message as ShellMessage, Shell};
use enzimos_shell::{
    i18n::tr,
    notifications::{
        card,
        model::{Archived, Notification},
        payload::{Image, Urgency},
        presentation::announcement_label,
    },
    tr,
};
use enzui_theme::{Palette, WeightRung};
use enzui_widgets::{
    avatar::enz_avatar,
    button::{ButtonKind, ButtonSize, enz_button},
    clickable::{ClickableTokens, enz_clickable},
    hover_group::{HoverGroupStyle, enz_hover_group_with},
    icon::enz_icon,
    semantics_container::SemanticsContainer,
    text::{TextSize, enz_text},
    text_measure::{MeasureTypography, enz_text_measure_with},
    toolbar_icon::enz_toolbar_icon,
};
use iced::{
    Alignment, Element, Length,
    widget::{column, container, row, stack},
};

/// Room between a row's edge, which its hover fill reaches, and its contents.
pub(super) const PAD: f32 = 8.0;
pub(super) const ROW_GAP: f32 = 2.0;
const GAP: f32 = 10.0;
const PICTURE: f32 = 32.0;
const BADGE: f32 = 16.0;
const RADIUS: f32 = 10.0;
const LINE: f32 = 1.35;
pub(super) const BUTTON: f32 = 26.0;
pub(super) const BUTTON_GAP: f32 = 6.0;
const BLOCK_GAP: f32 = 10.0;
const PROGRESS: f32 = 4.0;
const PREVIEW: f32 = 128.0;
/// The end of a row, which holds its time or, under the pointer, its buttons.
const END: f32 = 80.0;

/// What a row shows, from a current or a past notification.
struct Words<'a> {
    title: &'a str,
    body: &'a str,
    time: String,
    unread: bool,
    critical: bool,
}

fn meta_px(text: f32) -> f32 {
    (text - 2.0).max(10.0)
}

pub(super) fn row_height(text: f32) -> f32 {
    ((text + text - 1.0) * LINE + 14.0)
        .ceil()
        .max(PICTURE + 12.0)
}

/// A message's body lines and their height at the width a full row gives it.
fn body_lines(body: &str, text: f32, width: f32) -> (usize, f32) {
    let width = (width - 2.0 * PAD - PICTURE - GAP).max(1.0);
    let measured = enz_text_measure_with(
        body,
        width,
        MeasureTypography::new(TextSize::Body).pin_size_px(text - 1.0),
    );
    (measured.line_count, measured.line_height)
}

impl Shell {
    pub(super) fn notification_text(&self) -> f32 {
        f32::from(self.metrics.text)
    }

    pub(crate) fn row_picture(
        &self,
        name: &str,
        image: Option<&Image>,
        app_icon: Option<&std::path::Path>,
        icon: &str,
        size: f32,
        badged: bool,
    ) -> Element<'static, ShellMessage> {
        let app = |size: f32| -> Element<'static, ShellMessage> {
            app_icon.map_or_else(
                || {
                    container(enz_icon(icon).size(size * 0.62).into_element())
                        .center(size)
                        .into()
                },
                |path| enzimos_shell::icon_theme::source(path).into_element(size),
            )
        };
        let face =
            image.filter(|image| self.desired_settings.notifications.images && !image.preview());
        let Some(face) = face else {
            return app(size);
        };
        let mut layers = stack![
            enz_avatar(name)
                .avatar_size(size)
                .image(face.handle())
                .into_element()
        ];
        if badged && app_icon.is_some() {
            layers = layers.push(
                container(app(BADGE))
                    .width(size)
                    .height(size)
                    .align_x(Alignment::End)
                    .align_y(Alignment::End),
            );
        }
        layers.into()
    }

    fn row_words<'a>(&self, words: &Words<'a>, palette: &Palette) -> Element<'a, ShellMessage> {
        let text = self.notification_text();
        let mut lines = column![
            enz_text(words.title.to_owned())
                .announce(false)
                .size_px(text)
                .weight_rung(if words.unread {
                    WeightRung::Semibold
                } else {
                    WeightRung::Medium
                })
                .color(if words.critical {
                    palette.danger
                } else {
                    palette.text
                })
                .single_line_elided()
                .full_width()
                .into_element()
        ]
        .width(Length::Fill);
        if !words.body.trim().is_empty() {
            let first = words
                .body
                .lines()
                .find(|line| !line.trim().is_empty())
                .unwrap_or_default();
            lines = lines.push(
                enz_text(first.to_owned())
                    .announce(false)
                    .size_px(text - 1.0)
                    .color(palette.text_muted)
                    .single_line_elided()
                    .full_width()
                    .into_element(),
            );
        }
        lines.into()
    }

    fn row_time(&self, time: String, palette: &Palette) -> Element<'static, ShellMessage> {
        enz_text(time)
            .announce(false)
            .size_px(meta_px(self.notification_text()))
            .color(palette.text_muted)
            .lines(1)
            .into_element()
    }

    /// Fills under the pointer and opens the message when pressed.
    fn row_surface<'a>(
        &self,
        id: String,
        name: String,
        open: Option<ShellMessage>,
        lit: bool,
        palette: &Palette,
        content: impl Fn(bool) -> Element<'a, ShellMessage> + 'a,
    ) -> Element<'a, ShellMessage> {
        let palette = palette.clone();
        let fill = iced::Color {
            a: 0.07,
            ..palette.text
        };
        enz_hover_group_with(move |hovered| {
            let content = content(hovered);
            match &open {
                None => content,
                Some(open) => enz_clickable(content, open.clone())
                    .aria_label(name.clone())
                    .description(tr("shell-open"))
                    .id(format!("{id}:open").into())
                    .padding(0)
                    .radius(RADIUS)
                    .min_hit(0.0)
                    .tokens(ClickableTokens {
                        hover_overlay: iced::Color::TRANSPARENT,
                        pressed_overlay: iced::Color::TRANSPARENT,
                        ..ClickableTokens::from_palette(&palette)
                    })
                    .width(Length::Fill)
                    .into_element(),
            }
        })
        .style(move |_, hovered| HoverGroupStyle {
            background: if hovered && lit {
                fill
            } else {
                iced::Color::TRANSPARENT
            },
            radius: RADIUS,
            ..HoverGroupStyle::NONE
        })
        .fill_width()
        .into_element()
    }

    pub(super) fn entry_name(entry: &Notification) -> String {
        if entry.draft.summary.is_empty() {
            entry.origin.label.clone()
        } else {
            entry.draft.summary.clone()
        }
    }

    fn entry_open(entry: &Notification) -> Option<ShellMessage> {
        (!entry.origin.is_internal() || entry.draft.permits_action("default"))
            .then(|| message(Message::Activate(entry.key)))
    }

    fn entry_busy(&self, entry: &Notification) -> bool {
        self.notification.action_pending(&entry.key)
            || self
                .notification
                .reply
                .as_ref()
                .is_some_and(|reply| reply.key == entry.key && !reply.text.is_empty())
    }

    /// One line of a message, with its buttons under the pointer.
    pub(super) fn note_row<'a>(
        &'a self,
        entry: &'a Notification,
        popup: bool,
        palette: &Palette,
    ) -> Element<'a, ShellMessage> {
        let id = key_id(entry.key);
        let height = row_height(self.notification_text());
        let content = {
            let id = id.clone();
            let palette = palette.clone();
            move |hovered: bool| -> Element<'a, ShellMessage> {
                let words = Words {
                    title: if entry.draft.summary.is_empty() {
                        &entry.origin.label
                    } else {
                        &entry.draft.summary
                    },
                    body: &entry.draft.body,
                    time: self.entry_time(entry, popup),
                    unread: entry.unread,
                    critical: entry.draft.urgency == Urgency::Critical,
                };
                let more = enz_toolbar_icon("chevron-down", message(Message::Expand(entry.key)))
                    .size(24.0, 14.0)
                    .aria_label(tr("shell-show-more"))
                    .tooltip("")
                    .id(format!("{id}:details").into())
                    .into_element();
                // Only what is before the arrow changes, so a press that brings the pointer
                // still ends on the arrow.
                let before = if hovered {
                    row![
                        self.later_icon(entry, &id),
                        enz_toolbar_icon("x", message(Message::Dismiss(entry.key)))
                            .size(24.0, 14.0)
                            .aria_label(tr("shell-dismiss-notification"))
                            .tooltip("")
                            .id(format!("{id}:dismiss").into())
                            .enabled(!self.entry_busy(entry))
                            .into_element(),
                    ]
                } else {
                    row![self.row_time(words.time.clone(), &palette)]
                };
                let end = row![before.align_y(Alignment::Center), more]
                    .spacing(if hovered { 0 } else { 4 })
                    .align_y(Alignment::Center);
                container(
                    row![
                        self.row_picture(
                            words.title,
                            entry.draft.image.as_ref(),
                            entry.origin.app_icon.as_deref(),
                            &entry.origin.icon,
                            PICTURE,
                            true,
                        ),
                        self.row_words(&words, &palette),
                        container(end)
                            .width(enzui_theme::text_scale::ui_px(END))
                            .align_x(Alignment::End),
                    ]
                    .spacing(GAP)
                    .align_y(Alignment::Center),
                )
                .padding([0.0, PAD])
                .center_y(height)
                .width(Length::Fill)
                .into()
            }
        };
        let surface = self.row_surface(
            id,
            Self::entry_name(entry),
            Self::entry_open(entry).filter(|_| !entry.is_ringing()),
            true,
            palette,
            content,
        );
        self.note_region(entry, popup, false, surface)
    }

    /// Whether the buttons of a message can be pressed.
    pub(crate) fn note_ready(&self, entry: &Notification) -> bool {
        self.notification.ready() && !self.entry_busy(entry)
    }

    fn later_icon<'a>(&self, entry: &Notification, id: &str) -> Option<Element<'a, ShellMessage>> {
        entry.can_wait().then(|| {
            enz_toolbar_icon("clock", message(Message::Postpone(entry.key)))
                .size(24.0, 14.0)
                .aria_label(tr(if entry.later.is_some() {
                    "shell-notifications-later-change"
                } else {
                    "shell-later"
                }))
                .id(format!("{id}:later").into())
                .enabled(!self.entry_busy(entry))
                .into_element()
        })
    }

    fn note_region<'a>(
        &'a self,
        entry: &'a Notification,
        popup: bool,
        expanded: bool,
        content: Element<'a, ShellMessage>,
    ) -> Element<'a, ShellMessage> {
        let announcement = if popup {
            self.notification
                .arrivals
                .announcement(entry.key, entry.draft.urgency)
        } else {
            enzui_core::live_region::Announcement::Silent
        };
        SemanticsContainer::new(
            content,
            announcement.region(announcement_label(
                &entry.origin.label,
                &entry.draft.summary,
                &entry.draft.body,
                expanded,
            )),
        )
        .id(format!("{}:region", key_id(entry.key)).into())
        .into()
    }

    /// "now" and "5 min" in a pop-up; the time of day in the list, or when a
    /// message put off comes back.
    fn entry_time(&self, entry: &Notification, popup: bool) -> String {
        if let Some(until) = entry.later {
            self.coming_time(until)
        } else if popup {
            super::view::relative_minutes(entry.received_at.elapsed().as_secs() / 60)
        } else {
            self.time_of_day(entry.received_ms)
        }
    }

    fn coming_time(&self, until_ms: u64) -> String {
        use chrono::TimeZone;
        i64::try_from(until_ms)
            .ok()
            .and_then(|ms| chrono::Local.timestamp_millis_opt(ms).single())
            .filter(|at| at.date_naive() == chrono::Local::now().date_naive())
            .map_or_else(
                || tr("shell-tomorrow").into(),
                |at| enzimos_shell::i18n::time(&at, self.desired_settings.session.clock_24h),
            )
    }

    pub(super) fn time_of_day(&self, received_ms: u64) -> String {
        use chrono::TimeZone;
        let now = chrono::Local::now();
        i64::try_from(received_ms)
            .ok()
            .and_then(|ms| chrono::Local.timestamp_millis_opt(ms).single())
            .filter(|at| at.date_naive() == now.date_naive())
            .map_or_else(
                || super::view::relative_time(received_ms),
                |at| enzimos_shell::i18n::time(&at, self.desired_settings.session.clock_24h),
            )
    }

    /// Whether a pop-up shows this message with its buttons even among others.
    pub(super) fn pops_whole(&self, entry: &Notification) -> bool {
        entry.is_ringing()
            || entry.draft.urgency == Urgency::Critical
            || self.notification.expanded == Some(entry.key)
            || self.toast_replying(entry.key)
    }

    fn whole_lines(&self, entry: &Notification, popup: bool) -> usize {
        if popup && self.notification.expanded != Some(entry.key) {
            self.desired_settings.notifications.style.toast_lines()
        } else {
            12
        }
    }

    fn whole_buttons<'a>(
        &'a self,
        entry: &'a Notification,
        popup: bool,
    ) -> Vec<(&'a str, Element<'a, ShellMessage>)> {
        let id = key_id(entry.key);
        let ready = self.notification.ready() && !self.notification.action_pending(&entry.key);
        let busy = self.entry_busy(entry);
        let mut buttons = Vec::new();
        if self.notification.postponing == Some(entry.key) {
            buttons.extend(super::later::When::offered().map(|when| {
                (
                    when.label(),
                    enz_button(when.label(), message(Message::Later(entry.key, when)))
                        .kind(ButtonKind::Secondary)
                        .size(ButtonSize::Sm)
                        .id(format!("{id}:later:{}", when.key()).into())
                        .enabled(ready && !busy)
                        .into_element(),
                )
            }));
            return buttons;
        }
        if entry.draft.reply.is_some() {
            let label = tr("shell-reply");
            buttons.push((
                label,
                enz_button(label, message(Message::Reply(entry.key)))
                    .kind(ButtonKind::Primary)
                    .size(ButtonSize::Sm)
                    .id(format!("{id}:reply").into())
                    .enabled(ready)
                    .into_element(),
            ));
        }
        for action in super::view::visible_actions(entry, popup) {
            buttons.push((
                action.label.as_str(),
                enz_button(
                    action.label.clone(),
                    message(Message::Invoke(entry.key, action.key.clone())),
                )
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .id(format!("{id}:action:{}", action.key).into())
                .enabled(ready && !busy)
                .into_element(),
            ));
        }
        if entry.can_wait() {
            let label = tr("shell-later");
            buttons.push((
                label,
                enz_button(label, message(Message::Postpone(entry.key)))
                    .kind(ButtonKind::Quiet)
                    .size(ButtonSize::Sm)
                    .id(format!("{id}:later").into())
                    .enabled(ready && !busy)
                    .into_element(),
            ));
        }
        buttons
    }

    pub(super) fn whole_height(&self, entry: &Notification, popup: bool, width: f32) -> f32 {
        let text = self.notification_text();
        let mut words = text * LINE;
        if !entry.draft.body.trim().is_empty() {
            let (lines, line) = body_lines(&entry.draft.body, text, width);
            words += 2.0 + lines.min(self.whole_lines(entry, popup)) as f32 * line;
        }
        if entry.draft.value.is_some() {
            words += 6.0 + PROGRESS;
        }
        let mut height = words.max(PICTURE);
        if self.preview_image(entry).is_some() {
            height += BLOCK_GAP + PREVIEW;
        }
        if self.replying(entry) {
            height += BLOCK_GAP + card::REPLY_ROW;
            let suggested = self.suggestions_height(entry, width);
            if suggested > 0.0 {
                height += BLOCK_GAP + suggested;
            }
        } else {
            let rows = card::action_rows(
                self.desired_settings.notifications.style,
                width,
                self.whole_buttons(entry, popup)
                    .into_iter()
                    .map(|(label, _)| (label, ())),
            )
            .len();
            if rows > 0 {
                height += BLOCK_GAP + rows as f32 * BUTTON + (rows - 1) as f32 * BUTTON_GAP;
            }
        }
        (height + 2.0 * PAD).ceil()
    }

    fn preview_image<'a>(&self, entry: &'a Notification) -> Option<&'a Image> {
        entry
            .draft
            .image
            .as_ref()
            .filter(|image| self.desired_settings.notifications.images && image.preview())
    }

    fn replying(&self, entry: &Notification) -> bool {
        self.notification
            .reply
            .as_ref()
            .is_some_and(|reply| reply.key == entry.key)
    }

    /// A message with its text and its buttons.
    pub(super) fn note_whole<'a>(
        &'a self,
        entry: &'a Notification,
        popup: bool,
        width: f32,
        palette: &Palette,
    ) -> Element<'a, ShellMessage> {
        let id = key_id(entry.key);
        let height = self.whole_height(entry, popup, width);
        let expanded = self.notification.expanded == Some(entry.key);
        let content = {
            let id = id.clone();
            let palette = palette.clone();
            move |_: bool| -> Element<'a, ShellMessage> {
                let text = self.notification_text();
                let lines = self.whole_lines(entry, popup);
                let time = self.entry_time(entry, popup);
                let mut top = row![
                    enz_text(Self::entry_name(entry))
                        .announce(false)
                        .size_px(text)
                        .weight_rung(WeightRung::Semibold)
                        .color(if entry.draft.urgency == Urgency::Critical {
                            palette.danger
                        } else {
                            palette.text
                        })
                        .single_line_elided()
                        .full_width()
                        .into_element(),
                    self.row_time(
                        if popup && entry.origin.label != entry.draft.summary {
                            format!("{} · {time}", entry.origin.label)
                        } else {
                            time
                        },
                        &palette,
                    ),
                ]
                .spacing(6)
                .height((text * LINE).ceil())
                .align_y(Alignment::Center);
                if !entry.is_ringing() {
                    top = top.push(
                        enz_toolbar_icon("x", message(Message::Dismiss(entry.key)))
                            .size(20.0, 14.0)
                            .aria_label(tr("shell-dismiss-notification"))
                            .tooltip("")
                            .id(format!("{id}:dismiss").into())
                            .enabled(!self.entry_busy(entry))
                            .into_element(),
                    );
                }
                if expanded {
                    top = top.push(
                        enz_toolbar_icon("chevron-up", message(Message::Expand(entry.key)))
                            .size(20.0, 14.0)
                            .aria_label(tr("shell-show-less"))
                            .tooltip("")
                            .id(format!("{id}:details").into())
                            .into_element(),
                    );
                }
                let mut words = column![top].spacing(2).width(Length::Fill);
                if !entry.draft.body.trim().is_empty() {
                    words = words.push(
                        enz_text(entry.draft.body.clone())
                            .announce(false)
                            .size_px(text - 1.0)
                            .color(palette.text_muted)
                            .wrap(true)
                            .lines(lines as u16)
                            .width(Length::Fill)
                            .into_element(),
                    );
                }
                if let Some(value) = entry.draft.value {
                    words = words.push(
                        container(card::progress(value, &palette))
                            .padding(iced::Padding::default().top(4.0)),
                    );
                }
                let mut blocks = column![
                    row![
                        self.row_picture(
                            &entry.draft.summary,
                            entry.draft.image.as_ref(),
                            entry.origin.app_icon.as_deref(),
                            &entry.origin.icon,
                            PICTURE,
                            true,
                        ),
                        words,
                    ]
                    .spacing(GAP)
                ];
                if let Some(image) = self.preview_image(entry) {
                    blocks = blocks.push(
                        container(
                            iced::widget::image(image.handle())
                                .width(Length::Fill)
                                .height(PREVIEW)
                                .border_radius(8.0),
                        )
                        .padding(iced::Padding::default().top(BLOCK_GAP)),
                    );
                }
                blocks = blocks.push(iced::widget::space().height(Length::Fill));
                blocks = blocks.push(if self.replying(entry) {
                    let mut answer = column![self.toast_reply_row(entry, popup)];
                    if let Some(suggested) = self.suggestions(entry, width, palette.text_muted) {
                        answer = answer.push(suggested);
                    }
                    Element::from(answer.spacing(BLOCK_GAP))
                } else {
                    column(
                        card::action_rows(
                            self.desired_settings.notifications.style,
                            width,
                            self.whole_buttons(entry, popup),
                        )
                        .into_iter()
                        .map(|buttons| row(buttons).spacing(BUTTON_GAP).height(BUTTON).into()),
                    )
                    .spacing(BUTTON_GAP)
                    .into()
                });
                container(blocks)
                    .padding(PAD)
                    .width(Length::Fill)
                    .height(height)
                    .into()
            }
        };
        let surface = self.row_surface(
            id,
            Self::entry_name(entry),
            Self::entry_open(entry).filter(|_| !entry.is_ringing() && !self.replying(entry)),
            !self.replying(entry),
            palette,
            content,
        );
        self.note_region(entry, popup, expanded, surface)
    }

    /// A message from the saved history.
    pub(super) fn past_height(&self, entry: &Archived, width: f32) -> f32 {
        let text = self.notification_text();
        if self.notification.expanded_history != Some(entry.id) {
            return row_height(text);
        }
        let (lines, line) = body_lines(&entry.body, text, width);
        (text * LINE + 2.0 + lines as f32 * line + 2.0 * PAD).ceil()
    }

    pub(super) fn past_row<'a>(
        &'a self,
        entry: &'a Archived,
        width: f32,
        palette: &Palette,
    ) -> Element<'a, ShellMessage> {
        let expanded = self.notification.expanded_history == Some(entry.id);
        let height = self.past_height(entry, width);
        let id = format!("historical:{}", entry.id);
        let title = if entry.summary.is_empty() {
            &entry.source
        } else {
            &entry.summary
        };
        let inks = palette.clone();
        let content = move |_: bool| -> Element<'a, ShellMessage> {
            let palette = &inks;
            let words = Words {
                title,
                body: if expanded { "" } else { &entry.body },
                time: self.time_of_day(entry.received_ms),
                unread: false,
                critical: false,
            };
            let mut lines = column![self.row_words(&words, palette)].spacing(2);
            if expanded {
                lines = lines.push(
                    enz_text(entry.body.clone())
                        .announce(false)
                        .size_px(self.notification_text() - 1.0)
                        .color(palette.text_muted)
                        .wrap(true)
                        .width(Length::Fill)
                        .into_element(),
                );
            }
            let content = row![
                self.row_picture(title, entry.image.as_ref(), None, "bell", PICTURE, true),
                lines,
                self.row_time(words.time.clone(), palette),
            ]
            .spacing(GAP)
            .align_y(if expanded {
                Alignment::Start
            } else {
                Alignment::Center
            });
            let body = container(content).width(Length::Fill);
            if expanded {
                body.padding(PAD).height(height).into()
            } else {
                body.padding([0.0, PAD]).center_y(height).into()
            }
        };
        let surface = self.row_surface(
            id,
            title.clone(),
            Some(message(Message::HistoricalDetails(entry.id))),
            true,
            palette,
            content,
        );
        SemanticsContainer::new(
            surface,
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

    /// The line under pop-ups that counts what is not shown and opens the list.
    pub(super) fn popup_more(&self, count: usize, palette: &Palette) -> Element<'_, ShellMessage> {
        let text = meta_px(self.notification_text()) + 1.0;
        enz_clickable(
            container(
                row![
                    enz_text(tr!("shell-notifications-more", "count" => count))
                        .size_px(text)
                        .color(palette.text_muted)
                        .full_width()
                        .into_element(),
                    crate::quick_search::results::key_hint(&["Super", "N"]),
                ]
                .spacing(GAP)
                .align_y(Alignment::Center),
            )
            .padding([0.0, PAD])
            .center_y(MORE),
            message(Message::Toggle),
        )
        .aria_label(tr("shell-notifications-open-list"))
        .id("notification-popup-more".into())
        .padding(0)
        .radius(RADIUS)
        .min_hit(0.0)
        .width(Length::Fill)
        .into_element()
    }
}

/// The height of the line that counts what pop-ups leave out.
pub(super) const MORE: f32 = 32.0;

#[cfg(test)]
mod tests {
    use super::*;
    use enzimos_shell::notifications::{
        model::{Model, Policy},
        origin::Origin,
        payload::Draft,
    };
    use iced::{
        Event, Point, Size,
        advanced::{renderer::Headless, shell},
        mouse, touch,
    };
    use iced_runtime::{
        core::window,
        user_interface::{Cache, UserInterface},
    };

    #[test]
    fn a_press_on_the_arrow_never_dismisses_the_message() {
        let mut messages = Model::new(1, Policy::default()).unwrap();
        let draft = Draft::parse((
            "Mail".into(),
            0,
            String::new(),
            "Anna".into(),
            "Lunch?".into(),
            Vec::new(),
            std::collections::HashMap::new(),
            -1,
        ))
        .unwrap();
        let now = std::time::Instant::now();
        let posted = messages.post(Origin::fixture("Mail", 7), draft, now, 0, false);
        let entry = posted.unwrap().notification.unwrap();
        assert!(entry.can_wait());
        let app = crate::shell_tests::controls_shell();
        let mut renderer = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            iced::advanced::renderer::Settings::default(),
            Some("tiny-skia"),
        ))
        .unwrap();
        let size = Size::new(400.0, 50.0);
        let arrow = Point::new(size.width - PAD - 12.0, size.height / 2.0);
        let finger = touch::Finger(1);
        for (press, release) in [
            (
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ),
            (
                Event::Touch(touch::Event::FingerPressed {
                    id: finger,
                    position: arrow,
                }),
                Event::Touch(touch::Event::FingerLifted {
                    id: finger,
                    position: arrow,
                }),
            ),
        ] {
            let row = app.note_row(&entry, true, &Palette::dark());
            let mut screen = UserInterface::build(row, size, Cache::default(), &mut renderer);
            let mut bus = shell::Bus::new();
            for event in [press, release] {
                let _ = screen.update(
                    &window::Headless,
                    &shell::Waker::noop(),
                    &[event],
                    mouse::Cursor::Available(arrow),
                    &mut renderer,
                    &mut bus,
                );
            }
            assert!(matches!(
                bus.messages(),
                [ShellMessage::Notification(Message::Expand(key))] if *key == entry.key
            ));
        }
    }
}
