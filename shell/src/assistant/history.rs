//! The saved chats: a list for the panel, and one with a preview for the Ask bar.

use super::{HistoryAction, Message, SessionRow, message};
use crate::{Message as ShellMessage, Shell};
use chrono::{DateTime, Local, NaiveDate};
use enzimos_shell::{i18n::tr, tr};
use enzui_core::semantics::{Role, Semantics};
use enzui_theme::{Palette, text_scale::ui_px};
use enzui_widgets::{
    button::{ButtonKind, ButtonSize, enz_button},
    hover_group::{HoverGroupStyle, enz_hover_group_with},
    markdown::enz_markdown,
    pressable::{PressableStyle, SurfaceColors, enz_pressable},
    scroll_view::enz_scroll_view,
    search_field::enz_search_field,
    text::enz_text,
    text_field::enz_text_field,
    toolbar_icon::enz_toolbar_icon,
};
use iced::{
    Alignment, Color, Element, Length, Padding,
    font::Weight,
    widget::{column, container, row, space, stack},
};

pub(super) const SEARCH: &str = "assistant-search";
/// The room for the Ask bar's list and preview.
pub(super) const BAR_HISTORY: f32 = 340.0;
const LIST_WIDTH: f32 = 330.0;
/// The room at a row's end for its time, or its two buttons.
const ROW_END: f32 = 62.0;

/// The group a chat belongs to, counted in calendar days.
fn day_group(day: NaiveDate, today: NaiveDate) -> &'static str {
    match (today - day).num_days() {
        ..=0 => "shell-assistant-today",
        1 => "shell-assistant-yesterday",
        2..=7 => "shell-assistant-last-week",
        _ => "shell-assistant-earlier",
    }
}

fn local(updated: i64) -> DateTime<Local> {
    DateTime::from_timestamp(updated, 0)
        .unwrap_or_default()
        .with_timezone(&Local)
}

/// Saved text on one line, without its Markdown marks.
pub(super) fn plain(text: &str) -> String {
    text.replace("```card", "")
        .replace(['*', '`', '#'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

impl Shell {
    pub(super) fn assistant_in_bar(&self) -> bool {
        self.assistant
            .panel
            .as_ref()
            .is_some_and(|pane| pane.spot == enzimos_shell::compositor::Spot::Bar)
    }

    fn chat_time(&self, updated: i64) -> String {
        let at = local(updated);
        let days = (Local::now().date_naive() - at.date_naive()).num_days();
        match days {
            ..=1 => enzimos_shell::i18n::time(&at, self.desired_settings.session.clock_24h),
            2..=7 => at.format("%a").to_string(),
            _ => at.format("%-d %b").to_string(),
        }
    }

    fn chats_locked(&self) -> bool {
        self.assistant.approval_busy || self.assistant.running.is_some()
    }

    pub(super) fn assistant_search(&self) -> Element<'_, ShellMessage> {
        enz_search_field(&self.assistant.history_search, |value| {
            message(Message::HistorySearch(value))
        })
        .placeholder(tr("shell-assistant-search-chats"))
        .on_clear(message(Message::HistorySearch(String::new())))
        .id(SEARCH)
        .width(Length::Fill)
        .into_element()
    }

    fn chat_buttons(
        &self,
        session: &SessionRow,
        color: Option<Color>,
    ) -> Element<'static, ShellMessage> {
        let mut tokens = self.icon_tokens();
        if let Some(color) = color {
            tokens.icon_color = color;
            tokens.disabled_color = color;
        }
        let enabled = !self.chats_locked();
        let button = |icon: &'static str, label: String, id: String, action| {
            enz_toolbar_icon(icon, message(Message::HistoryAction(Some(action))))
                .tokens(tokens)
                .size(28.0, 15.0)
                .aria_label(label)
                .tooltip("")
                .id(id.into())
                .enabled(enabled)
                .into_element()
        };
        let (id, title) = (session.id.clone(), session.title.clone());
        row![
            button(
                "pencil",
                tr!("shell-assistant-rename-chat", "title" => title.clone()),
                format!("assistant-rename-{id}"),
                HistoryAction::Rename {
                    id: id.clone(),
                    title: title.clone()
                },
            ),
            button(
                "trash-2",
                tr!("shell-assistant-delete-chat", "title" => title.clone()),
                format!("assistant-delete-{id}"),
                HistoryAction::Delete { id, title },
            ),
        ]
        .spacing(2)
        .into()
    }

    /// The question a row turns into while its chat is renamed or deleted.
    fn chat_action<'a>(
        &'a self,
        action: &'a HistoryAction,
        palette: &Palette,
    ) -> Element<'a, ShellMessage> {
        let busy = self.assistant.approval_busy;
        let buttons = |cancel: &str, submit: &str, kind, enabled: bool| {
            row![
                enz_button(cancel.to_owned(), message(Message::HistoryAction(None)))
                    .kind(ButtonKind::Quiet)
                    .size(ButtonSize::Sm)
                    .id("assistant-history-cancel".into())
                    .enabled(!busy)
                    .into_element(),
                enz_button(submit.to_owned(), message(Message::SaveHistoryAction))
                    .kind(kind)
                    .size(ButtonSize::Sm)
                    .id("assistant-history-save".into())
                    .enabled(enabled && !busy)
                    .into_element(),
            ]
            .spacing(4)
        };
        let body: Element<'a, ShellMessage> = match action {
            HistoryAction::Rename { title, .. } => column![
                enz_text_field("", tr("shell-assistant-chat-title"), title, |value| {
                    message(Message::ChatTitle(value))
                })
                .id("assistant-chat-title".into())
                .aria_label(tr("shell-assistant-chat-title"))
                .on_submit(message(Message::SaveHistoryAction))
                .into_element(),
                container(buttons(
                    tr("shell-cancel"),
                    tr("shell-save"),
                    ButtonKind::Secondary,
                    !title.trim().is_empty()
                ))
                .align_right(Length::Fill),
            ]
            .spacing(6)
            .into(),
            HistoryAction::Delete { title, .. } => column![
                enz_text(tr!("shell-assistant-delete-question", "title" => title.clone()))
                    .size_px(ui_px(13.0))
                    .weight(Weight::Semibold)
                    .wrap(true)
                    .into_element(),
                row![
                    enz_text(tr("shell-assistant-delete-detail"))
                        .size_px(ui_px(12.0))
                        .color(palette.text_muted)
                        .wrap(true)
                        .width(Length::Fill)
                        .into_element(),
                    buttons(
                        tr("shell-assistant-keep"),
                        tr("shell-assistant-delete"),
                        ButtonKind::Destructive,
                        true
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(4)
            .into(),
        };
        container(body).padding([8, 10]).width(Length::Fill).into()
    }

    fn chat_row<'a>(
        &'a self,
        session: &'a SessionRow,
        palette: &Palette,
        in_bar: bool,
    ) -> Element<'a, ShellMessage> {
        let muted = palette.text_muted;
        let state = &self.assistant;
        let open = state.session.as_deref() == Some(session.id.as_str());
        let picked = in_bar
            && state
                .preview
                .as_ref()
                .is_some_and(|preview| preview.id == session.id);
        let palette = palette.clone();
        let time = self.chat_time(session.updated);
        let wash = Color {
            a: 0.06,
            ..palette.text
        };
        let build = move |hovered: bool| -> Element<'a, ShellMessage> {
            let words = column![
                enz_text(session.title.clone())
                    .size_px(ui_px(13.0))
                    .weight(Weight::Semibold)
                    .single_line_elided()
                    .into_element(),
                enz_text(plain(&session.preview))
                    .size_px(ui_px(12.0))
                    .color(muted)
                    .single_line_elided()
                    .into_element(),
            ]
            .spacing(3);
            let press = enz_pressable(
                container(words).width(Length::Fill).into(),
                message(if in_bar {
                    Message::Pick(session.id.clone())
                } else {
                    Message::Open(session.id.clone())
                }),
            )
            .id(format!("assistant-session-{}", session.id).into())
            .semantics(
                Semantics::new(Role::Button)
                    .label(format!("{}, {time}", session.title))
                    .selected(open || picked),
            )
            .style(PressableStyle::Plain)
            // The whole row lights up, with its time and buttons.
            .surface_colors_resolved(|_| SurfaceColors {
                hover_background: Some(Color::TRANSPARENT),
                ..SurfaceColors::default()
            })
            .padding([8, 10])
            .width(Length::Fill)
            .into_element();
            let end: Element<'a, ShellMessage> = if open {
                row![
                    enzui_widgets::status_dot::enz_status_dot(
                        enzui_widgets::status_dot::StatusKind::Info
                    )
                    .size(6.0)
                    .into_element(),
                    enz_text(tr("shell-assistant-open-chat"))
                        .size_px(ui_px(12.0))
                        .color(muted)
                        .into_element(),
                ]
                .spacing(6)
                .align_y(Alignment::Center)
                .into()
            } else {
                enz_text(time.clone())
                    .size_px(ui_px(12.0))
                    .color(muted)
                    .into_element()
            };
            let end = if hovered && !in_bar {
                space().into()
            } else {
                end
            };
            // The buttons keep their place, so they stay reachable by keyboard.
            let end: Element<'a, ShellMessage> = if in_bar {
                container(end)
                    .padding(Padding {
                        right: 10.0,
                        ..Padding::ZERO
                    })
                    .into()
            } else {
                stack![
                    container(end)
                        .align_right(ui_px(ROW_END))
                        .center_y(Length::Fill)
                        .padding(Padding {
                            right: 6.0,
                            ..Padding::ZERO
                        }),
                    container(self.chat_buttons(session, (!hovered).then_some(Color::TRANSPARENT)))
                        .align_right(ui_px(ROW_END))
                        .center_y(Length::Fill),
                ]
                .height(ui_px(32.0))
                .into()
            };
            row![press, end].align_y(Alignment::Center).into()
        };
        enz_hover_group_with(build)
            .style(move |_, hovered| HoverGroupStyle {
                background: if hovered || picked {
                    wash
                } else {
                    Color::TRANSPARENT
                },
                radius: 10.0,
                ..HoverGroupStyle::NONE
            })
            .width(Length::Fill)
            .into_element()
    }

    fn assistant_chats<'a>(&'a self, palette: &Palette, in_bar: bool) -> Element<'a, ShellMessage> {
        let state = &self.assistant;
        let today = Local::now().date_naive();
        let mut list = column![].spacing(2);
        let mut group = None;
        for session in state.matching_sessions() {
            let next = day_group(local(session.updated).date_naive(), today);
            if group != Some(next) {
                list = list.push(
                    container(
                        enz_text(tr(next))
                            .size_px(ui_px(12.0))
                            .weight(Weight::Medium)
                            .color(palette.text_muted)
                            .into_element(),
                    )
                    .padding(Padding {
                        top: if group.is_some() { 12.0 } else { 2.0 },
                        left: 10.0,
                        bottom: 4.0,
                        right: 0.0,
                    }),
                );
                group = Some(next);
            }
            let action = state.history_action.as_ref().filter(|action| {
                let (HistoryAction::Rename { id, .. } | HistoryAction::Delete { id, .. }) = action;
                *id == session.id
            });
            list = list.push(match action {
                Some(action) => self.chat_action(action, palette),
                None => self.chat_row(session, palette, in_bar),
            });
        }
        if group.is_none() {
            list = list.push(
                container(
                    enz_text(tr(if state.history_search.trim().is_empty() {
                        "shell-no-chats-yet"
                    } else {
                        "shell-assistant-no-chat-matches"
                    }))
                    .size_px(ui_px(13.0))
                    .color(palette.text_muted)
                    .into_element(),
                )
                .padding([8, 10]),
            );
        }
        let mut content = column![
            enz_scroll_view(list)
                .height(Length::Fill)
                .scrollbar_tokens(self.tokens().scrollbar)
                .into_element()
        ]
        .spacing(8);
        if let Some(error) = &state.error {
            content = content.push(
                enz_text(error.clone())
                    .size_px(ui_px(12.0))
                    .color(palette.danger)
                    .wrap(true)
                    .into_element(),
            );
        }
        content.height(Length::Fill).into()
    }

    /// The panel's list of saved chats.
    pub(super) fn assistant_history(&self, palette: &Palette) -> Element<'_, ShellMessage> {
        column![
            self.assistant_search(),
            self.assistant_chats(palette, false)
        ]
        .spacing(8)
        .height(Length::Fill)
        .into()
    }

    /// The Ask bar's list, with the picked chat's last answer beside it.
    pub(super) fn assistant_bar_history(&self, palette: &Palette) -> Element<'_, ShellMessage> {
        let hair = Color {
            a: 0.1,
            ..palette.text
        };
        row![
            container(self.assistant_chats(palette, true)).width(LIST_WIDTH),
            container(space())
                .width(1)
                .height(Length::Fill)
                .style(move |_| container::background(hair)),
            container(self.assistant_preview(palette))
                .padding([4, 6])
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .spacing(12)
        .height(Length::Fill)
        .into()
    }

    fn assistant_preview(&self, palette: &Palette) -> Element<'_, ShellMessage> {
        let state = &self.assistant;
        let Some((preview, session)) = state.preview.as_ref().and_then(|preview| {
            let session = state.sessions.iter().find(|row| row.id == preview.id)?;
            Some((preview, session))
        }) else {
            return space().into();
        };
        let muted = palette.text_muted;
        let mut body = column![
            enz_text(session.title.clone())
                .size_px(16.0)
                .weight(Weight::Semibold)
                .wrap(true)
                .into_element(),
            enz_text(format!(
                "{}, {}",
                tr(day_group(
                    local(session.updated).date_naive(),
                    Local::now().date_naive()
                )),
                self.chat_time(session.updated)
            ))
            .size_px(ui_px(12.0))
            .color(muted)
            .into_element(),
        ]
        .spacing(6);
        match &preview.text {
            None => {}
            Some(Ok((question, answer))) => {
                body = body
                    .push(space().height(4))
                    .push(
                        enz_text(question.clone())
                            .size_px(ui_px(13.0))
                            .weight(Weight::Medium)
                            .color(muted)
                            .wrap(true)
                            .into_element(),
                    )
                    .push(
                        enz_markdown(answer)
                            .body_size(13.0)
                            .line_height_multiple(1.5)
                            .on_link_clicked(|url| message(Message::Link(url)))
                            .into_element(),
                    );
            }
            Some(Err(error)) => {
                body = body.push(
                    enz_text(error.clone())
                        .size_px(ui_px(12.0))
                        .color(palette.danger)
                        .wrap(true)
                        .into_element(),
                );
            }
        }
        column![
            enz_scroll_view(body)
                .height(Length::Fill)
                .scrollbar_tokens(self.tokens().scrollbar)
                .into_element(),
            row![
                enz_button(
                    tr("shell-assistant-open-this-chat"),
                    message(Message::Open(session.id.clone()))
                )
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .id("assistant-open-preview".into())
                .enabled(!self.chats_locked())
                .into_element(),
                space().width(Length::Fill),
                self.chat_buttons(session, None),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(8)
        .height(Length::Fill)
        .into()
    }
}
