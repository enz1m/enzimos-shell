//! The list the bell opens: what is waiting by app, then what is older.

use super::{
    model::Message,
    rows::{MORE, PAD, ROW_GAP},
    state::{center_padding, key_id, message},
};
use crate::{Message as ShellMessage, Shell};
use enzimos_shell::{
    compositor::ControlGeometry,
    i18n::tr,
    notifications::model::{Archived, Notification},
    tr,
};
use enzui_theme::WeightRung;
use enzui_widgets::{
    button::{ButtonKind, ButtonSize, enz_button},
    keyed_column::keyed_column,
    scroll_view::enz_scroll_view,
    status_page::{StatusPageVariant, enz_status_page},
    text::{TextSize, enz_text},
    toolbar_icon::enz_toolbar_icon,
};
use iced::{
    Alignment, Element, Length,
    widget::{column, container, row},
};
use std::time::Duration;

const HEADER: f32 = 32.0;
const HEADING: f32 = 28.0;
const REGION_GAP: f32 = 8.0;
const NOTE: f32 = 20.0;
const NOTICE: f32 = 30.0;
const SEARCH: f32 = 36.0;
const FOOTER: f32 = 32.0;
const EMPTY: f32 = 132.0;
const PAGE: usize = 24;
/// Read messages move to Earlier after this long.
const EARLIER: Duration = Duration::from_secs(3 * 60 * 60);
/// A longer group shows its newest messages and a line for the rest.
const FOLD_ABOVE: usize = 3;
const FOLDED: usize = 2;
const RECENT_HISTORY: usize = 5;

pub(super) enum Line<'a> {
    Heading(String),
    Current(&'a Notification),
    Past(&'a Archived),
    More {
        group: (String, String),
        count: usize,
    },
}

impl Shell {
    /// The panel's padding, less the room its rows keep for their hover fill.
    pub(super) fn notification_padding(
        &self,
        geometry: &ControlGeometry,
        edge: enzimos_shell::settings::BarEdge,
    ) -> iced::Padding {
        let mut padding = center_padding(geometry, edge, f32::from(self.metrics.radius));
        padding.left -= PAD;
        padding.right -= PAD;
        padding.top -= PAD / 2.0;
        padding.bottom -= PAD / 2.0;
        padding
    }

    /// The width of the panel and of a pop-up at the current text size.
    pub(super) fn notification_width(&self) -> f32 {
        self.desired_settings
            .notifications
            .shown_width(f32::from(self.metrics.text))
    }

    /// The width of a row inside the panel.
    pub(super) fn notification_row_width(&self) -> f32 {
        self.notification_width() - 2.0 * (enzimos_shell::panel_style::INSET - PAD)
    }

    fn list_lines(&self) -> Vec<Line<'_>> {
        let state = &self.notification;
        let (earlier, fresh): (Vec<_>, Vec<_>) =
            state.current_entries().into_iter().partition(|entry| {
                !entry.unread
                    && !entry.is_ringing()
                    && entry.later.is_none()
                    && entry.received_at.elapsed() > EARLIER
            });
        let mut lines = Vec::new();
        let (mut later, fresh): (Vec<_>, Vec<_>) =
            fresh.into_iter().partition(|entry| entry.later.is_some());
        for group in fresh.chunk_by(|a, b| a.origin.group() == b.origin.group()) {
            let origin = &group[0].origin;
            let key = (origin.principal.clone(), origin.label.clone());
            lines.push(Line::Heading(origin.label.clone()));
            let shown = if group.len() > FOLD_ABOVE && !state.unfolded.contains(&key) {
                FOLDED
            } else {
                group.len()
            };
            lines.extend(group[..shown].iter().map(|entry| Line::Current(entry)));
            if shown < group.len() {
                lines.push(Line::More {
                    group: key,
                    count: group.len() - shown,
                });
            }
        }
        if !later.is_empty() {
            later.sort_by_key(|entry| entry.later);
            lines.push(Line::Heading(tr("shell-later").into()));
            lines.extend(later.iter().map(|entry| Line::Current(entry)));
        }
        let past = state
            .snapshot
            .iter()
            .flat_map(|snapshot| snapshot.history.iter().take(RECENT_HISTORY));
        let mut older: Vec<_> = earlier
            .iter()
            .map(|entry| Line::Current(entry))
            .chain(past.map(Line::Past))
            .collect();
        if !older.is_empty() {
            lines.push(Line::Heading(tr("shell-notifications-earlier").into()));
            lines.append(&mut older);
        }
        lines
    }

    fn history_lines(&self) -> (Vec<Line<'_>>, usize) {
        let entries = self.notification.history_entries();
        let total = entries.len();
        let page = self.notification.page.min(total.saturating_sub(1) / PAGE);
        let mut lines = Vec::new();
        for group in entries
            .iter()
            .skip(page * PAGE)
            .take(PAGE)
            .collect::<Vec<_>>()
            .chunk_by(|a, b| a.group() == b.group())
        {
            lines.push(Line::Heading(group[0].source.clone()));
            lines.extend(group.iter().map(|entry| Line::Past(entry)));
        }
        (lines, total)
    }

    fn lists_whole(&self, entry: &Notification) -> bool {
        entry.is_ringing() || self.notification.expanded == Some(entry.key)
    }

    fn lines_height(&self, lines: &[Line<'_>]) -> f32 {
        let width = self.notification_row_width();
        lines
            .iter()
            .map(|line| match line {
                Line::Heading(_) => HEADING,
                Line::Current(entry) if self.lists_whole(entry) => {
                    self.whole_height(entry, false, width)
                }
                Line::Current(_) => super::rows::row_height(self.notification_text()),
                Line::Past(entry) => self.past_height(entry, width),
                Line::More { .. } => MORE,
            })
            .sum::<f32>()
            + lines.len().saturating_sub(1) as f32 * ROW_GAP
    }

    fn history_offered(&self) -> bool {
        self.desired_settings.notifications.policy.history
            || self
                .notification
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| !snapshot.history.is_empty())
    }

    /// The notice under the title while messages arrive quietly.
    fn quiet_note(&self) -> Option<&'static str> {
        let quiet = self
            .notification
            .effective_policy
            .as_ref()
            .is_some_and(|policy| policy.dnd);
        quiet.then(|| tr("shell-notifications-quiet-note"))
    }

    pub(super) fn notification_center_height(&self) -> f32 {
        let state = &self.notification;
        let notices = [&state.error, &state.shortcut_error, &state.storage_error]
            .into_iter()
            .filter(|notice| notice.is_some())
            .count() as f32
            * (NOTICE + REGION_GAP);
        let retry = if state.ready() {
            0.0
        } else {
            FOOTER + REGION_GAP
        };
        let draft = if self.orphaned_reply().is_some() {
            SEARCH + REGION_GAP
        } else {
            0.0
        };
        let body = if state.history {
            // The unfiltered list sizes the panel, so typing does not move it.
            let rows = state
                .snapshot
                .as_ref()
                .map_or(0, |snapshot| snapshot.history.len().min(PAGE));
            SEARCH
                + REGION_GAP
                + if rows == 0 {
                    EMPTY
                } else {
                    HEADING * 2.0
                        + rows as f32
                            * (super::rows::row_height(self.notification_text()) + ROW_GAP)
                }
        } else {
            let lines = self.list_lines();
            let note = self.quiet_note().map_or(0.0, |_| NOTE + REGION_GAP);
            let footer = if self.history_offered() {
                FOOTER + REGION_GAP
            } else {
                0.0
            };
            note + footer
                + if lines.is_empty() {
                    EMPTY
                } else {
                    self.lines_height(&lines)
                }
        };
        (2.0 * enzimos_shell::panel_style::INSET - PAD
            + HEADER
            + REGION_GAP
            + body
            + notices
            + retry
            + draft)
            .clamp(160.0, 720.0)
    }

    /// A reply being written to a message that has since changed or closed.
    fn orphaned_reply(&self) -> Option<&super::model::Reply> {
        self.notification
            .reply
            .as_ref()
            .filter(|reply| self.notification.current(reply.key).is_none())
    }

    fn list_header(&self) -> Element<'_, ShellMessage> {
        let title = |text: &str| {
            enz_text(text.to_owned())
                .size_px(enzimos_shell::panel_style::title_px(
                    self.notification_text(),
                ))
                .weight_rung(WeightRung::Semibold)
                .into_element()
        };
        let space = || iced::widget::space().width(Length::Fill);
        let content = if self.notification.history {
            let mut header = row![
                enz_toolbar_icon("chevron-left", message(Message::History(false)))
                    .size(28.0, 16.0)
                    .aria_label(tr("shell-back"))
                    .tooltip("")
                    .id("notification-history-back".into())
                    .into_element(),
                title(tr("shell-history-2")),
                space(),
            ];
            if !self.notification.history_entries().is_empty() {
                header = header.push(
                    enz_button(
                        tr("shell-clear-all-history"),
                        message(Message::ClearHistory),
                    )
                    .kind(ButtonKind::QuietDestructive)
                    .size(ButtonSize::Sm)
                    .id("notification-clear-history".into())
                    .into_element(),
                );
            }
            header
        } else {
            let dnd = self.desired_settings.notifications.policy.dnd;
            let mut header = row![
                title(tr("shell-notifications")),
                space(),
                enz_button(tr("shell-notifications-quiet"), message(Message::Dnd(!dnd)))
                    .icon(if dnd { "bell-off" } else { "moon" })
                    .kind(ButtonKind::Secondary)
                    .selected(dnd)
                    .size(ButtonSize::Sm)
                    .aria_label(tr("shell-do-not-disturb"))
                    .id("notification-dnd".into())
                    .into_element(),
            ];
            if self
                .notification
                .current_entries()
                .iter()
                .any(|entry| entry.clears_with_others())
            {
                header = header.push(
                    enz_toolbar_icon("check-check", message(Message::DismissAll))
                        .size(28.0, 16.0)
                        .tooltip(tr("shell-clear-all"))
                        .aria_label(tr("shell-clear-all"))
                        .id("notification-clear-all".into())
                        .into_element(),
                );
            }
            header
        };
        container(content.spacing(8).align_y(Alignment::Center))
            .padding([0.0, PAD])
            .center_y(HEADER)
            .into()
    }

    fn list_line<'a>(
        &'a self,
        line: Line<'a>,
        palette: &enzui_theme::Palette,
    ) -> (String, Element<'a, ShellMessage>) {
        let width = self.notification_row_width();
        match line {
            Line::Heading(label) => (
                format!("heading:{label}"),
                container(
                    enz_text(label)
                        .size_px((self.notification_text() - 1.0).max(10.0))
                        .weight_rung(WeightRung::Medium)
                        .color(palette.text_muted)
                        .heading(enzui_core::semantics::HeadingLevel::Section)
                        .lines(1)
                        .into_element(),
                )
                .padding(iced::Padding::from([4.0, PAD]))
                .height(HEADING)
                .align_y(Alignment::End)
                .into(),
            ),
            Line::Current(entry) => (
                key_id(entry.key),
                if self.lists_whole(entry) {
                    self.note_whole(entry, false, width, palette)
                } else {
                    self.note_row(entry, false, palette)
                },
            ),
            Line::Past(entry) => (
                format!("historical:{}", entry.id),
                self.past_row(entry, width, palette),
            ),
            Line::More { group, count } => {
                let id = format!("more:{}:{}", group.0, group.1);
                let label = tr!(
                    "shell-notifications-more-from",
                    "count" => count,
                    "app" => group.1.clone()
                );
                (
                    id.clone(),
                    container(
                        enz_button(label, message(Message::Unfold(group)))
                            .kind(ButtonKind::Quiet)
                            .size(ButtonSize::Sm)
                            .id(id.into())
                            .into_element(),
                    )
                    .padding(iced::Padding::default().left(PAD + 32.0))
                    .center_y(MORE)
                    .into(),
                )
            }
        }
    }

    fn list_empty(&self) -> Element<'_, ShellMessage> {
        let searching = !self.notification.history_query.trim().is_empty();
        let (title, description, icon) = if !self.notification.history {
            (
                tr("shell-notifications-nothing-new"),
                self.last_notification()
                    .unwrap_or_else(|| tr("shell-new-notifications-will-appear-here").to_owned()),
                "bell",
            )
        } else if searching {
            (
                tr("shell-no-matches"),
                tr("shell-try-another-source-title-or-message").into(),
                "search",
            )
        } else {
            (
                tr("shell-no-saved-notifications"),
                tr("shell-past-notifications-will-appear-here-while-history-is-enabled").into(),
                "history",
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
    }

    /// Who wrote last, when history keeps it.
    fn last_notification(&self) -> Option<String> {
        let last = self.notification.snapshot.as_ref()?.history.first()?;
        Some(tr!(
            "shell-notifications-last",
            "name" => if last.summary.is_empty() { last.source.clone() } else { last.summary.clone() },
            "time" => self.time_of_day(last.received_ms),
        ))
    }

    pub(super) fn notification_list_view(
        &self,
        geometry: &ControlGeometry,
    ) -> Element<'_, ShellMessage> {
        let state = &self.notification;
        let palette = self
            .window_tokens(state.center.as_ref().map(|pane| pane.window))
            .palette;
        let mut regions: Vec<(String, Element<'_, ShellMessage>)> =
            vec![("header".into(), self.list_header())];
        let line = |text: String, color| {
            container(
                enz_text(text)
                    .size(TextSize::Footnote)
                    .color(color)
                    .wrap(true)
                    .lines(2)
                    .into_element(),
            )
            .padding([0.0, PAD])
        };
        let (lines, total) = if state.history {
            regions.push((
                "history-search".into(),
                enzui_widgets::search_field::enz_search_field(&state.history_query, |query| {
                    message(Message::HistoryQuery(query))
                })
                .placeholder(tr("shell-search-source-title-or-message"))
                .id("notification-history-search")
                .radius(SEARCH / 2.0)
                .width(Length::Fill)
                .focus_on_mount(true)
                .into_element(),
            ));
            self.history_lines()
        } else {
            if let Some(note) = self.quiet_note() {
                regions.push((
                    "quiet".into(),
                    line(note.into(), palette.text_muted).height(NOTE).into(),
                ));
            }
            (self.list_lines(), 0)
        };
        for (id, notice) in [
            ("error", state.error.clone()),
            (
                "shortcut-error",
                state
                    .shortcut_error
                    .as_ref()
                    .map(|error| tr!("shell-shortcut", "arg0" => error.clone())),
            ),
            (
                "storage-error",
                state
                    .storage_error
                    .as_ref()
                    .map(|error| tr!("shell-history", "arg0" => error.clone())),
            ),
        ] {
            if let Some(notice) = notice {
                regions.push((id.into(), line(notice, palette.danger).into()));
            }
        }
        if !state.ready() {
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
        regions.push((
            "list".into(),
            if lines.is_empty() {
                self.list_empty()
            } else {
                enz_scroll_view(
                    keyed_column(
                        lines
                            .into_iter()
                            .map(|line| self.list_line(line, &palette))
                            .collect(),
                    )
                    .spacing(ROW_GAP)
                    .width(Length::Fill),
                )
                .height(Length::Fill)
                .width(Length::Fill)
                .id("notification-list".into())
                .scrollbar_tokens(self.tokens().scrollbar)
                .into_element()
            },
        ));
        if let Some(reply) = self.orphaned_reply() {
            regions.push((
                "reply".into(),
                self.reply_field(reply.key, None, &reply.text, "notification-reply"),
            ));
        }
        if state.history && total > PAGE {
            let page = state.page.min(total.saturating_sub(1) / PAGE);
            let step = |label, to, enabled, id: &'static str| {
                enz_button(label, message(Message::Page(to)))
                    .id(id.into())
                    .enabled(enabled)
                    .kind(ButtonKind::Quiet)
                    .size(ButtonSize::Sm)
                    .into_element()
            };
            regions.push((
                "pages".into(),
                row![
                    step(
                        tr("shell-previous"),
                        page.saturating_sub(1),
                        page > 0,
                        "notification-previous-page"
                    ),
                    enz_text(format!("{} / {}", page + 1, total.div_ceil(PAGE))).into_element(),
                    step(
                        tr("shell-next"),
                        page + 1,
                        (page + 1) * PAGE < total,
                        "notification-next-page"
                    ),
                ]
                .spacing(6)
                .align_y(Alignment::Center)
                .into(),
            ));
        } else if !state.history && self.history_offered() {
            regions.push((
                "history".into(),
                container(
                    enz_button(tr("shell-history-2"), message(Message::History(true)))
                        .icon("history")
                        .kind(ButtonKind::Quiet)
                        .size(ButtonSize::Sm)
                        .id("notification-history".into())
                        .into_element(),
                )
                .center_y(FOOTER)
                .into(),
            ));
        }
        container(column![
            keyed_column(regions)
                .spacing(REGION_GAP)
                .height(Length::Fill)
                .width(Length::Fill)
        ])
        .padding(self.notification_padding(geometry, self.bar))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }
}
