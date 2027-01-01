#[path = "permissions.rs"]
mod permissions;
use super::{
    COMPOSER, Message, Screenshots, TRANSCRIPT, attachments, history, message, resize, shortcuts,
    transcript::{Body, CHANGES, Call, Change, Decision, Pixels, Row, ToolStatus, summarize},
};
use crate::{Message as ShellMessage, Shell, region};
use enzimos_shell::ai_readiness::Readiness;
use enzimos_shell::morph::Morph;
use enzimos_shell::tr;
use enzimos_shell::{agent_harness::ApprovalMode, i18n::tr};
use enzui_theme::{Palette, text_scale::ui_px};
use enzui_widgets::{
    button::{ButtonIconPosition, ButtonKind, ButtonSize, ButtonSizeTokens, enz_button},
    code_block::enz_code_block,
    context_menu_host::enz_optional_point_context_menu_host,
    file_drop::enz_file_drop_target_with_receipt,
    frame_clock::{enz_frame_clock, frame_clock_phase},
    icon::enz_icon,
    markdown::{self, enz_markdown_blocks},
    menu_button::enz_kebab_menu_button,
    motion::{MotionEffect, motion},
    pressable::{PressableStyle, enz_pressable},
    selection_scope::{enz_selection_row, enz_selection_scope, selection_row_key},
    spinner::enz_spinner,
    tail_follow::enz_tail_follow,
    text::enz_text,
    text_area::{TextAreaVariant, enz_text_area},
    toolbar_icon::enz_toolbar_icon,
    virtual_list::enz_virtual_list_with_geometry,
};
use iced::{
    Alignment, Color, Element, Length, Padding, Size,
    alignment::Horizontal,
    font::Weight,
    widget::{column, container, mouse_area, row, space, stack, text_editor},
};

const BODY: f32 = 13.0;
/// The rows of a card inside an answer.
const ITEM: f32 = 13.0;
const SMALL: f32 = 12.0;
const TINY: f32 = 11.0;
const PANEL_INSET: f32 = 12.0;
/// The shortest model name before the permission button gets its own row.
const SHORT_NAME: f32 = 56.0;
const HEADER: f32 = 36.0;
/// The box of the icon buttons in the header and the composer.
const ICON: f32 = 28.0;
/// The longest question set as a heading.
const HEADING: usize = 140;
const SHEET_GAP: f32 = 6.0;
const HANDLE: f32 = 18.0;
const REQUEST_ROW: f32 = 48.0;
/// The part of the panel whose height follows its text: the composer, or the
/// whole quick question.
const FOOT: &str = "assistant-foot";
/// The Ask bar's height for the shortcuts list.
const BAR_SHORTCUTS: f32 = 400.0;

fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::from_rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

fn tool_icon(tool: &str) -> &'static str {
    match tool {
        "bash" | "command" | "run_command" => "terminal",
        "file_read" | "read_file" => "eye",
        "file_write" | "write_file" | "file_rename" => "file-pen",
        "files_list" | "search_files" => "folder-search",
        "screenshot" => "camera",
        "zoom_picture" => "eye",
        "render_chart" => "chart-column",
        "web_search" => "globe",
        _ => "wrench",
    }
}

fn seconds(millis: u64) -> String {
    if millis < 1000 {
        tr!("shell-ms", "arg0" => format!("{:}", millis))
    } else {
        format!("{:.1} s", millis as f32 / 1000.0)
    }
}

/// A quiet inset for the details of an answer.
fn well<'a>(
    content: impl Into<Element<'a, ShellMessage>>,
    fill: Color,
) -> Element<'a, ShellMessage> {
    container(content)
        .padding([12, 14])
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(fill.into()),
            border: iced::Border::default().rounded(12.0),
            ..Default::default()
        })
        .into()
}

fn field_style(radius: f32) -> impl Fn(&iced::Theme) -> container::Style {
    move |theme| {
        let palette = enzui_widgets::theme_lookup::palette(theme);
        container::Style {
            background: Some(palette.field.into()),
            border: iced::Border {
                color: palette.field_border,
                width: 1.0,
                radius: radius.into(),
            },
            ..Default::default()
        }
    }
}

impl Shell {
    pub(crate) fn assistant_view(&self, id: iced::window::Id) -> Option<Element<'_, ShellMessage>> {
        if self.assistant.owns_trigger(id) {
            return Some(self.assistant_trigger(id));
        }
        let pane = self
            .assistant
            .panel
            .as_ref()
            .filter(|pane| pane.window == id)?;
        let state = &self.assistant;
        let layout = &pane.layout;
        let radius = f32::from(self.metrics.radius);
        let width = self.assistant_body_width();
        let mut attachment = layout.attachment;
        if let enzimos_shell::reveal::Attachment::Island { center, .. } = &mut attachment {
            *center = match layout.side {
                Horizontal::Left => *center,
                Horizontal::Center => width / 2.0,
                Horizontal::Right => *center - (layout.body.width - width),
            };
        }
        let mut popup = self.popup(
            id,
            pane.visible && !state.attachment_loader.choosing(),
            attachment,
            message(Message::Hidden(id)),
        );
        popup.bottom = layout.bottom;
        let shadow = enzimos_shell::reveal::margins(layout.bottom, attachment);
        let shadows = Size::new(shadow.left + shadow.right, shadow.top + shadow.bottom);
        let far = attachment.join(radius);
        let full = self.assistant_full();
        let limit = layout.body.height + shadows.height;
        let inner = self.assistant_padding();
        // The bar and the quick question are as tall as what they hold.
        let (height, fits) = if state.quick {
            (shadows.height + inner.top + inner.bottom, true)
        } else if self.assistant_in_bar() {
            let sheet = if state.shortcuts {
                ui_px(HEADER) + BAR_SHORTCUTS
            } else if state.history {
                history::BAR_HISTORY
            } else if state.transcript.is_empty() {
                ui_px(HEADER)
                    + if !state.fetching && self.assistant_service_line().is_some() {
                        32.0
                    } else {
                        0.0
                    }
            } else {
                ui_px(HEADER) + state.transcript.geometry().total_height() + 6.0
            } + if self.assistant_covered_request().is_some() {
                ui_px(REQUEST_ROW) + SHEET_GAP
            } else {
                0.0
            };
            (
                shadows.height + inner.top + inner.bottom + sheet + SHEET_GAP * 2.0,
                true,
            )
        } else if full {
            // The body runs past the window by the room its far side keeps, so
            // it meets the frame's opposite edge.
            let past = if layout.bottom {
                shadow.top
            } else {
                shadow.bottom
            };
            (layout.window.height + past + far, false)
        } else {
            (limit, false)
        };
        let panel = enz_file_drop_target_with_receipt(self.assistant_panel(), |drop| {
            message(Message::Attachments(attachments::Message::Drop(drop)))
        })
        .enabled(pane.visible && state.attachments_available())
        .copy_only(true)
        .key((state.session.as_deref(), state.history));
        let column = layout.tall.then_some(enzimos_shell::reveal::Column {
            room: layout.window.height,
            sideways: full,
        });
        // An open menu can reach past the body, so the whole window listens.
        let shaped = !state.menu_open();
        let panel = region::popup_in_slot(panel.into(), popup, column, shaped);
        let measured = move |size: Size| message(Message::PanelHeight(id, size.height));
        let panel = iced::widget::sensor(panel)
            .on_show(measured)
            .on_resize(measured);
        let mut morph = Morph::new(
            panel,
            Size::new(width + shadows.width, height),
            layout.side,
            layout.bottom,
            &self.tokens().iced_theme(),
        )
        .moving(pane.started && state.drag.is_none());
        if fits {
            morph = morph.fit(FOOT.into(), limit);
        }
        Some(morph.into())
    }

    /// The room inside the body: its inset, and what its joins to the frame take.
    fn assistant_padding(&self) -> Padding {
        let Some(pane) = &self.assistant.panel else {
            return Padding::new(PANEL_INSET);
        };
        let radius = f32::from(self.metrics.radius);
        let (left, right) = pane.layout.attachment.insets(radius);
        let far = pane.layout.attachment.join(radius);
        let inset = if self.assistant.quick {
            16.0
        } else {
            PANEL_INSET
        };
        // The handle that changes the height sits on the far edge.
        let handle = if self.assistant_can_fill() { 4.0 } else { 0.0 };
        let (near, away) = (inset, inset - 2.0 + far + handle);
        Padding {
            top: if pane.layout.bottom { away } else { near },
            bottom: if self.assistant.history && !self.assistant.quick && !self.assistant_in_bar() {
                if pane.layout.bottom { 0.0 } else { far + handle }
            } else if pane.layout.bottom {
                near
            } else {
                away
            },
            left: inset + left,
            right: inset + right,
        }
    }

    /// Only a frame has an opposite edge the panel can grow to, and a dock can
    /// stand in the way.
    pub(super) fn assistant_can_fill(&self) -> bool {
        self.metrics.islands.is_none()
            && !self.assistant.quick
            && !self.assistant_in_bar()
            && self
                .assistant
                .panel
                .as_ref()
                .is_some_and(|pane| pane.layout.can_fill)
    }

    /// The request that waits for an answer, while another page covers it.
    fn assistant_covered_request(&self) -> Option<String> {
        let state = &self.assistant;
        (state.history || state.shortcuts)
            .then(|| state.transcript.waiting())
            .flatten()
    }

    fn assistant_request_row(
        &self,
        request: String,
        palette: &Palette,
    ) -> Element<'_, ShellMessage> {
        let line = row![
            enz_icon("shield-alert")
                .size(ui_px(18.0))
                .tint(palette.tone_warning_fg)
                .into_element(),
            column![
                enz_text(request)
                    .size_px(ui_px(ITEM))
                    .weight(Weight::Semibold)
                    .color(palette.text)
                    .single_line_elided()
                    .into_element(),
                enz_text(tr("shell-assistant-waiting-for-you"))
                    .size_px(ui_px(SMALL))
                    .color(palette.text_muted)
                    .single_line_elided()
                    .into_element(),
            ]
            .width(Length::Fill)
            .spacing(1),
            enz_button(tr("shell-assistant-back"), message(Message::ShowRequest))
                .size(ButtonSize::Sm)
                .into_element(),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let back = mix(palette.surface, palette.text, 0.06);
        container(line)
            .padding([0, 10])
            .center_y(ui_px(REQUEST_ROW))
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(back.into()),
                border: iced::Border::default().rounded(12.0),
                ..Default::default()
            })
            .into()
    }

    fn assistant_panel(&self) -> Element<'_, ShellMessage> {
        let palette = self.tokens().palette;
        let state = &self.assistant;
        let in_bar = self.assistant_in_bar();
        let padding = self.assistant_padding();
        if state.quick {
            return container(self.assistant_quick(&palette))
                .padding(padding)
                .width(Length::Fill)
                .into();
        }
        let mut content = column![].spacing(SHEET_GAP);
        if !(in_bar && state.history) {
            content = content.push(self.assistant_header());
        }
        let body: Element<'_, ShellMessage> = if state.shortcuts {
            self.assistant_shortcuts()
        } else if state.history && in_bar {
            self.assistant_bar_history(&palette)
        } else if state.history {
            self.assistant_history(&palette)
        } else if state.transcript.is_empty() && state.running.is_none() {
            if state.fetching {
                space().into()
            } else {
                self.assistant_empty(&palette, in_bar)
            }
        } else {
            self.assistant_transcript(&palette)
        };
        let body = motion(body, true, MotionEffect::Fade);
        let request = self.assistant_covered_request();
        let gap = if request.is_some() { SHEET_GAP } else { 0.0 };
        // Always in place, so a request that arrives does not take the page's
        // focus away.
        let request = request.map(|request| self.assistant_request_row(request, &palette));
        let request = container(request).padding(Padding::ZERO.bottom(gap));
        content = content.push(column![request, container(body).height(Length::Fill)]);
        let foot = if state.history && in_bar {
            Some(self.assistant_finder(&palette))
        } else if state.history || state.shortcuts {
            None
        } else {
            Some(self.assistant_foot(&palette))
        };
        if !state.history || in_bar {
            content = content.push(container(foot).id(FOOT).width(Length::Fill));
        }
        let content = container(content)
            .padding(padding)
            .width(Length::Fill)
            .height(Length::Fill);
        if in_bar {
            return content.into();
        }
        let grip = mouse_area(
            container(
                container(space().width(2).height(26)).style(move |_| container::Style {
                    background: Some(mix(palette.surface, palette.text, 0.23).into()),
                    border: iced::Border::default().rounded(1.0),
                    ..Default::default()
                }),
            )
            .center_x(10)
            .center_y(Length::Fill),
        )
        .on_press(message(Message::Resize(resize::Message::Start)))
        .interaction(iced::mouse::Interaction::ResizingHorizontally);
        let radius = f32::from(self.metrics.radius);
        let attachment = state
            .panel
            .as_ref()
            .map(|pane| pane.layout.attachment)
            .unwrap_or_default();
        let (left, right) = attachment.insets(radius);
        // The grip stands on the body's free side, past the room of its join.
        let grip = container(grip)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                left,
                right,
                ..Padding::ZERO
            });
        let grip = if self.assistant_on_right() {
            grip.align_left(Length::Fill)
        } else {
            grip.align_right(Length::Fill)
        };
        let mut layers = stack![content, grip];
        if self.assistant_can_fill() {
            layers = layers.push(self.assistant_handle(attachment.join(radius)));
        }
        layers.into()
    }

    /// The handle on the panel's far edge that grows it to the screen's height
    /// and back.
    fn assistant_handle(&self, far: f32) -> Element<'_, ShellMessage> {
        let full = self.desired_settings.assistant_full_height;
        let bottom = self
            .assistant
            .panel
            .as_ref()
            .is_none_or(|pane| pane.layout.bottom);
        let label = tr(if full {
            "shell-assistant-normal-height"
        } else {
            "shell-assistant-use-full-height"
        });
        let handle = enz_toolbar_icon(
            if full == bottom {
                "chevron-down"
            } else {
                "chevron-up"
            },
            message(Message::FullHeight(!full)),
        )
        .tokens(self.icon_tokens())
        .size(HANDLE, 14.0)
        .aria_label(label)
        .tooltip(label)
        .id("assistant-full-height".into())
        .into_element();
        let edge = container(handle).padding(Padding {
            top: if bottom { far + 1.0 } else { 0.0 },
            bottom: if bottom { 0.0 } else { far + 1.0 },
            ..Padding::ZERO
        });
        let edge = container(edge).center_x(Length::Fill).height(Length::Fill);
        if bottom {
            edge.align_top(Length::Fill)
        } else {
            edge.align_bottom(Length::Fill)
        }
        .into()
    }

    /// One question in place of the panel: the chat it goes to and a field.
    fn assistant_quick(&self, palette: &Palette) -> Element<'_, ShellMessage> {
        let state = &self.assistant;
        let title = if state.title.is_empty() {
            tr("shell-new-chat").to_owned()
        } else {
            state.title.clone()
        };
        let answer = history::plain(&state.transcript.ending().1);
        let mut body = column![
            enz_text(title)
                .size_px(ui_px(14.0))
                .weight(Weight::Semibold)
                .single_line_elided()
                .into_element(),
        ]
        .spacing(6);
        if !answer.is_empty() {
            body = body.push(
                enz_text(answer)
                    .size_px(ui_px(ITEM))
                    .color(palette.text_muted)
                    .wrap(true)
                    .lines(2)
                    .into_element(),
            );
        }
        if let Some(error) = &state.error {
            body = body.push(
                enz_text(error.clone())
                    .size_px(ui_px(SMALL))
                    .color(palette.danger)
                    .wrap(true)
                    .into_element(),
            );
        }
        let field = row![
            container(self.assistant_input(tr("shell-assistant-quick"))).width(Length::Fill),
            self.assistant_send_button(ui_px(28.0)),
        ]
        .spacing(4)
        .align_y(Alignment::Center);
        let field = container(field)
            .padding(Padding {
                left: 8.0,
                right: 4.0,
                top: 3.0,
                bottom: 3.0,
            })
            .width(Length::Fill)
            .style(field_style(18.0));
        container(body.push(space().height(4)).push(field))
            .id(FOOT)
            .width(Length::Fill)
            .into()
    }

    /// The Ask bar while it searches the saved chats.
    fn assistant_finder(&self, _: &Palette) -> Element<'_, ShellMessage> {
        row![
            self.assistant_search(),
            enz_button(tr("shell-assistant-back"), message(Message::History(false)))
                .kind(ButtonKind::Quiet)
                .size(ButtonSize::Sm)
                .id("assistant-back".into())
                .into_element(),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    }

    /// What stays under the chat: an error, and the composer.
    fn assistant_foot(&self, palette: &Palette) -> Element<'_, ShellMessage> {
        let state = &self.assistant;
        let mut content = column![].spacing(SHEET_GAP);
        if let Some(error) = &state.error {
            content = content.push(
                container(
                    row![
                        enz_icon("circle-alert")
                            .size(ui_px(14.0))
                            .tint(palette.danger)
                            .into_element(),
                        enz_text(error.clone())
                            .size_px(ui_px(SMALL))
                            .wrap(true)
                            .into_element(),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([0, 4]),
            );
        }
        if state.export_failed {
            if let Some(id) = &state.session {
                content = content.push(
                    enz_button(tr("shell-try-again"), message(Message::Open(id.clone())))
                        .id("assistant-reload-chat".into())
                        .kind(ButtonKind::Secondary)
                        .size(ButtonSize::Sm)
                        .enabled(!state.approval_busy)
                        .into_element(),
                );
            }
        } else {
            content = content.push(self.assistant_composer(palette));
        }
        content.into()
    }

    fn assistant_header(&self) -> Element<'_, ShellMessage> {
        let state = &self.assistant;
        let tool = |icon: &'static str, label: &'static str, id: &'static str, event: Message| {
            enz_toolbar_icon(icon, message(event))
                .tokens(self.icon_tokens())
                .size(ICON, 16.0)
                .id(id.into())
                .aria_label(label)
        };
        let heading = |text: String| {
            enz_text(text)
                .size_px(ui_px(14.0))
                .weight(Weight::Semibold)
                .single_line_elided()
        };
        if state.shortcuts || state.history {
            let (title, back) = if state.shortcuts {
                ("shell-assistant-shortcuts", Message::Shortcuts(false))
            } else {
                ("shell-chats", Message::History(false))
            };
            let new = (!state.shortcuts).then(|| {
                enz_button(tr("shell-new-chat"), message(Message::NewChat))
                    .kind(ButtonKind::Secondary)
                    .size(ButtonSize::Sm)
                    .icon("plus")
                    .id("assistant-new".into())
                    .enabled(state.running.is_none() && !state.approval_busy)
                    .into_element()
            });
            return row![
                container(heading(tr(title).to_owned()).into_element())
                    .padding([0, 8])
                    .width(Length::Fill)
            ]
            .push(new)
            .push(
                tool("x", tr("shell-back-to-the-chat"), "assistant-back", back)
                    .tooltip("")
                    .into_element(),
            )
            .spacing(6)
            .align_y(Alignment::Center)
            .height(ui_px(HEADER))
            .into();
        }
        let muted = self.tokens().palette.text_muted;
        let title = if state.title.is_empty() {
            tr("shell-new-chat").to_owned()
        } else {
            state.title.clone()
        };
        let extras = [
            state.model_picker.progress.is_some(),
            state.approval_mode == ApprovalMode::AllowAll,
        ]
        .into_iter()
        .filter(|shown| *shown)
        .count() as f32;
        let chats = enz_pressable(
            row![
                heading(title.clone())
                    .text_max_width(
                        (self.assistant_body_width() - ui_px(190.0) - 64.0 * extras).max(90.0)
                    )
                    .into_element(),
                enz_icon("chevron-down")
                    .size(ui_px(14.0))
                    .tint(muted)
                    .into_element(),
            ]
            .spacing(5)
            .align_y(Alignment::Center)
            .into(),
            message(Message::History(true)),
        )
        .style(PressableStyle::Row)
        .radius(8.0)
        .padding([5, 8])
        .width(Length::Shrink)
        .id("assistant-history".into())
        .aria_label(format!("{title}, {}", tr("shell-chat-history")))
        .into_element();
        let progress = state.model_picker.progress.as_ref().map(|progress| {
            container(
                enzui_widgets::progress_bar::enz_progress_bar(progress.fraction())
                    .bar_height(4.0)
                    .label(&progress.label())
                    .into_element(),
            )
            .width(48)
        });
        let everything = (state.approval_mode == ApprovalMode::AllowAll).then(|| {
            enz_text(ApprovalMode::AllowAll.label())
                .size_px(ui_px(SMALL))
                .weight(Weight::Semibold)
                .color(self.tokens().palette.danger)
                .into_element()
        });
        let close = if self.assistant_full() {
            if self.assistant_on_right() {
                "panel-right-close"
            } else {
                "panel-left-close"
            }
        } else {
            "x"
        };
        row![chats, space().width(Length::Fill)]
            .push(progress)
            .push(everything)
            .push(
                tool(
                    "square-pen",
                    tr("shell-new-chat"),
                    "assistant-new",
                    Message::NewChat,
                )
                .tooltip(tr("shell-new-chat"))
                .enabled(state.running.is_none() && !state.approval_busy)
                .into_element(),
            )
            .push(
                enz_kebab_menu_button(&state.more.model, &state.more.state, |event| {
                    message(Message::More(event))
                })
                .alignment(enzui_core::placement::Alignment::End)
                .aria_label(tr("shell-assistant-more"))
                .menu_id("assistant-more".into())
                .into_element(),
            )
            .push(
                tool(
                    close,
                    tr("shell-close-the-assistant"),
                    "assistant-close",
                    Message::Close,
                )
                .tooltip("")
                .into_element(),
            )
            .spacing(4)
            .align_y(Alignment::Center)
            .height(ui_px(HEADER))
            .into()
    }

    /// Why an empty chat cannot be used yet. While on-device AI is set up, the
    /// composer says so instead.
    fn assistant_service_line(&self) -> Option<String> {
        match &self.assistant.service {
            _ if self.assistant.waiting_for_ai().is_some() => None,
            None => Some(tr("shell-starting-the-assistant").to_owned()),
            Some(Err(error)) => Some(error.clone()),
            Some(Ok(())) => None,
        }
    }

    fn assistant_empty(&self, palette: &Palette, in_bar: bool) -> Element<'_, ShellMessage> {
        let muted = palette.text_muted;
        let service = self.assistant_service_line().map(|line| {
            enz_text(line)
                .size_px(ui_px(SMALL))
                .color(muted)
                .into_element()
        });
        if in_bar {
            return container(service).padding([4, 8]).into();
        }
        container(
            column![
                enz_icon("ai.assistant")
                    .size(ui_px(26.0))
                    .tint(muted)
                    .into_element(),
                enz_text(tr("shell-how-can-i-help"))
                    .size_px(ui_px(16.0))
                    .weight(Weight::Semibold)
                    .into_element(),
            ]
            .push(service)
            .spacing(10)
            .align_x(Alignment::Center),
        )
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
    }

    fn assistant_transcript(&self, palette: &Palette) -> Element<'_, ShellMessage> {
        let state = &self.assistant;
        let palette = palette.clone();
        let elevated = palette.surface_elevated;
        let running = state.running.is_some();
        let can_revise = state.can_revise();
        let last = state.transcript.said_rows() as u64;
        let geometry = state.transcript.geometry();
        let viewport = state.viewport.max(200.0);
        let offset = if state.away {
            state.scroll
        } else {
            (geometry.total_height() - viewport).max(0.0)
        };
        let can_switch_default = state
            .model_picker
            .can_switch_to_default(&state.current_choice());
        let render = move |index: u64, row: &Row| {
            assistant_row(
                row,
                &palette,
                running,
                index,
                index + 1 == last,
                can_revise,
                can_switch_default,
            )
        };
        let mounted = render.clone();
        let list =
            enz_virtual_list_with_geometry(&state.transcript, geometry, move |index, row: &Row| {
                enz_selection_row(selection_row_key(&row.key), mounted(index, row))
            })
            .scroll_offset(offset)
            .viewport_height(viewport)
            .on_scroll(|viewport| message(Message::Scrolled(viewport)))
            .on_measure(move |measurement| {
                message(Message::Measured(
                    state.transcript.rows[measurement.index].key.clone(),
                    measurement,
                ))
            })
            .id(TRANSCRIPT.into())
            .overscan(4)
            .into_element();
        let rows = &state.transcript.rows;
        let list = enz_selection_scope(enz_tail_follow(list))
            .id(super::SELECTION)
            .context_id(super::SELECTION)
            .document_key(&state.session)
            .rendered_rows(
                rows.iter().map(|row| selection_row_key(&row.key)),
                move |index| render(index as u64, &rows[index]),
            )
            .on_context_invocation(|request| {
                message(Message::OpenSelectionMenu(
                    request.invocation,
                    request.selection.text,
                ))
            })
            .into_element();
        let list = enz_optional_point_context_menu_host(
            list,
            state
                .selection_menu
                .as_ref()
                .map(|menu| (&menu.model, &menu.state)),
            |event| message(Message::SelectionMenu(event)),
        )
        .label(tr("shell-copy"))
        .into_element();
        let list = container(list).height(Length::Fill);
        let mut content = column![list].spacing(4);
        if state.away {
            let label = tr("shell-jump-to-the-latest-message");
            let pill = enz_pressable(
                row![
                    enz_icon("arrow-down").size(ui_px(13.0)).into_element(),
                    enz_text(label).size_px(ui_px(SMALL)).into_element()
                ]
                .spacing(5)
                .align_y(Alignment::Center)
                .into(),
                message(Message::Latest),
            )
            .style(PressableStyle::Chip)
            .id("assistant-latest".into())
            .aria_label(label)
            .padding([3, 8])
            .width(Length::Shrink)
            .into_element();
            let pill = container(pill).style(move |_| container::Style {
                background: Some(elevated.into()),
                border: iced::Border {
                    radius: 6.0.into(),
                    ..Default::default()
                },
                shadow: iced::Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.3),
                    offset: iced::Vector::new(0.0, 2.0),
                    blur_radius: 8.0,
                },
                ..Default::default()
            });
            content = content.push(container(pill).center_x(Length::Fill));
        }
        content.width(Length::Fill).height(Length::Fill).into()
    }

    // The approval label is the composer's only long translated text, so it takes
    // its own line rather than being cut short beside the fixed-width controls.
    fn assistant_approval_needs_row(&self, stop_shown: bool) -> bool {
        if self.assistant_in_bar() {
            return false;
        }
        let (label, room) = self.assistant_toolbar_room(stop_shown);
        let picker = self
            .assistant_split_picker()
            .map_or_else(|| ui_px(170.0), |rest| rest + ui_px(SHORT_NAME));
        label > room - picker
    }

    /// How wide the model's name may be beside a thinking level, which stays whole.
    pub(super) fn assistant_model_name_width(&self, rest: f32) -> f32 {
        if self.assistant_in_bar() {
            return ui_px(84.0);
        }
        let state = &self.assistant;
        let stop_shown = state.running.is_some() && !state.composer.text().trim().is_empty();
        let (label, room) = self.assistant_toolbar_room(stop_shown);
        // The attach button moves up with the permission button.
        let beside = if self.assistant_approval_needs_row(stop_shown) {
            -(ui_px(ICON) + 3.0)
        } else {
            label
        };
        (room - beside - rest).clamp(ui_px(24.0), ui_px(84.0))
    }

    /// The width of the permission button, and what it and the model picker share.
    fn assistant_toolbar_room(&self, stop_shown: bool) -> (f32, f32) {
        let state = &self.assistant;
        let label = permissions::short_label(state.approval_mode)
            .chars()
            .count() as f32
            * 7.44
            + 55.0;
        let label = ui_px(label);
        let (left, right) = state
            .panel
            .as_ref()
            .map(|pane| pane.layout.attachment)
            .unwrap_or_default()
            .insets(f32::from(self.metrics.radius));
        let toolbar = self.assistant_body_width() - 2.0 * PANEL_INSET - left - right - 16.0;
        let camera = if state.screenshots == Screenshots::Off {
            0.0
        } else {
            ui_px(13.0) + 6.0
        };
        // Attach, stop, voice and send, with the spacing between them.
        let icon = ui_px(ICON) + 3.0;
        let stop = if stop_shown { icon } else { 0.0 };
        let mic = if self.system.dictation { icon } else { 0.0 };
        let fixed = icon + ui_px(32.0) + 3.0 + camera + stop + mic;
        (label, toolbar - fixed)
    }

    fn assistant_can_send(&self) -> bool {
        let state = &self.assistant;
        let draft = state.composer.text();
        let empty = draft.trim().is_empty();
        (!empty || (!state.files.is_empty() && state.revision.is_none() && state.running.is_none()))
            && (state.session.is_some() || !state.model_picker.needs_choice())
            && !state.composer_waiting()
            && !super::prompt_too_long(&draft)
            && !state.approval_busy
            && !state.confirming()
            && !state.steering
            && !state.attachment_loader.busy()
    }

    /// Send, or stop while a reply runs and nothing is written.
    fn assistant_send_button(&self, diameter: f32) -> Element<'_, ShellMessage> {
        let state = &self.assistant;
        let stop = state.running.is_some() && state.composer.text().trim().is_empty();
        let glyph = ui_px(16.0);
        enz_button(
            "",
            message(if stop { Message::Stop } else { Message::Send }),
        )
        .kind(ButtonKind::Primary)
        .icon(if stop { "square" } else { "arrow-up" })
        .icon_position(ButtonIconPosition::Only)
        .size_tokens(ButtonSizeTokens {
            height: diameter,
            padding_x: (diameter - glyph) / 2.0,
            radius: diameter / 2.0,
            icon_size: glyph,
            ..ButtonSizeTokens::MD
        })
        .id(enzui_core::identity::derive_id(
            &format!("{:?}", iced::advanced::widget::Id::from(COMPOSER)),
            "send-stop",
        ))
        .aria_label(tr(if stop { "shell-stop" } else { "shell-send" }))
        .tooltip("")
        .enabled(stop || self.assistant_can_send())
        .into_element()
    }

    fn assistant_input(&self, hint: &'static str) -> Element<'_, ShellMessage> {
        let state = &self.assistant;
        let waiting = state.composer_waiting();
        let can_send = self.assistant_can_send();
        let choices = &self.desired_settings.assistant_shortcuts;
        enz_text_area(&state.composer, |action| message(Message::Edit(action)))
            .placeholder(if waiting {
                tr("shell-assistant-getting-ready-placeholder")
            } else {
                hint
            })
            .enabled(!waiting)
            .read_only(state.model_picker.open || state.choosing_approval)
            .variant(TextAreaVariant::Plain)
            .auto_grow(1, 6)
            .id(COMPOSER)
            .aria_label(tr("shell-message-the-assistant"))
            .key_binding(move |key| {
                use enzimos_shell::shortcut_map::{AssistantShortcut as Shortcut, assistant_chord};
                use text_editor::{Binding, Status};
                if !matches!(key.status, Status::Focused { .. }) {
                    return None;
                }
                let chord = assistant_chord(&key.key, key.physical_key, key.modifiers)?.ok()?;
                if chord == Shortcut::Send.chord(choices) {
                    return Some(if can_send {
                        Binding::Custom(message(Message::Send))
                    } else {
                        Binding::Sequence(Vec::new())
                    });
                }
                if chord == Shortcut::NewLine.chord(choices) {
                    return Some(Binding::Enter);
                }
                if chord == Shortcut::Close.chord(choices)
                    || choices.get(&Shortcut::FocusNext) == Some(&chord)
                {
                    let action = if chord == Shortcut::Close.chord(choices) {
                        Shortcut::Close
                    } else {
                        Shortcut::FocusNext
                    };
                    return Some(Binding::Custom(shortcuts::event(
                        shortcuts::Message::Activate(action),
                    )));
                }
                matches!(chord.as_str(), "Return" | "SHIFT + Return")
                    .then(|| Binding::Sequence(Vec::new()))
            })
            .into_element()
    }

    fn assistant_composer(&self, palette: &Palette) -> Element<'_, ShellMessage> {
        let state = &self.assistant;
        let running = state.running.is_some();
        let draft = state.composer.text();
        let bytes = draft.trim().len();
        let too_long = super::prompt_too_long(&draft);
        let muted = palette.text_muted;
        let stop = running && bytes == 0;
        let in_bar = self.assistant_in_bar();
        let attach = enz_toolbar_icon(
            "paperclip",
            message(Message::Attachments(attachments::Message::Pick)),
        )
        .tokens(self.icon_tokens())
        .size(ICON, 16.0)
        .id("assistant-attach".into())
        .aria_label(tr("shell-assistant-attach-files"))
        .tooltip(tr("shell-assistant-attachment-limits"))
        .enabled(state.attachments_available())
        .into_element();
        let approval = self.permission_trigger(palette);
        let camera = (state.screenshots != Screenshots::Off).then(|| {
            enz_icon("camera")
                .size(ui_px(13.0))
                .tint(muted)
                .into_element()
        });
        let second_stop = (running && !stop).then(|| {
            enz_toolbar_icon("square", message(Message::Stop))
                .tokens(self.icon_tokens())
                .size(ICON, 16.0)
                .id("assistant-stop".into())
                .aria_label(tr("shell-stop"))
                .tooltip("")
                .into_element()
        });
        let speak = self.system.dictation.then(|| {
            enz_toolbar_icon("mic", message(Message::Speak))
                .tokens(self.icon_tokens())
                .size(ICON, 16.0)
                .id("assistant-speak".into())
                .aria_label(tr("shell-assistant-speak"))
                .tooltip(tr("shell-assistant-speak"))
                .enabled(!state.composer_waiting())
                .into_element()
        });
        let input = self.assistant_input(tr(if running {
            "shell-steer-the-reply"
        } else {
            "shell-assistant-ask-next"
        }));
        let send = self.assistant_send_button(ui_px(32.0));
        let card: Element<'_, ShellMessage> = if in_bar {
            row![attach, container(input).width(Length::Fill), approval]
                .push(camera)
                .push(self.assistant_model_picker())
                .push(second_stop)
                .push(speak)
                .push(send)
                .spacing(4)
                .align_y(Alignment::Center)
                .into()
        } else {
            let options = row![attach, approval].spacing(3).align_y(Alignment::Center);
            // In a narrow panel, attaching and permissions get a row above the rest.
            let (options_row, options) = if self.assistant_approval_needs_row(running && !stop) {
                (Some(options), None)
            } else {
                (None, Some(options))
            };
            let choices = row![]
                .push(options)
                .push(camera)
                .push(space().width(Length::Fill))
                .push(self.assistant_model_picker())
                .push(second_stop)
                .push(speak)
                .push(send)
                .spacing(3)
                .align_y(Alignment::Center);
            column![input]
                .push(options_row)
                .push(choices)
                .spacing(2)
                .into()
        };
        let card = container(card)
            .padding(if in_bar { [5, 6] } else { [6, 8] })
            .width(Length::Fill)
            .style(field_style(if in_bar { 22.0 } else { 16.0 }));
        let mut content = column![].spacing(6);
        if let Some(readiness) = state.waiting_for_ai() {
            content = content.push(assistant_readiness(
                readiness,
                state.model_picker.catalog_unavailable(),
                palette,
            ));
        }
        if state.revision.is_some() {
            content = content.push(
                row![
                    enz_text(tr("shell-assistant-editing-last"))
                        .size_px(ui_px(SMALL))
                        .wrap(true)
                        .into_element(),
                    enz_button(tr("shell-cancel"), message(Message::CancelEdit))
                        .kind(ButtonKind::Quiet)
                        .size(ButtonSize::Sm)
                        .id("assistant-cancel-edit".into())
                        .enabled(!running)
                        .into_element(),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        } else {
            for (index, file) in state.files.iter().enumerate() {
                let preview: Element<'_, ShellMessage> = match file.preview() {
                    Some(handle) => iced::widget::image(handle).width(30).height(26).into(),
                    None => enz_icon("file-text")
                        .size(ui_px(15.0))
                        .tint(muted)
                        .into_element(),
                };
                content = content.push(
                    row![
                        preview,
                        enz_text(file.name.as_ref())
                            .size_px(ui_px(SMALL))
                            .ellipsis(iced::widget::text::Ellipsis::End)
                            .into_element(),
                        space().width(Length::Fill),
                        enz_toolbar_icon(
                            "x",
                            message(Message::Attachments(attachments::Message::Remove(index)))
                        )
                        .tokens(self.icon_tokens())
                        .size(22.0, 13.0)
                        .aria_label(format!(
                            "{} {}",
                            tr("shell-assistant-remove-attachment"),
                            file.name
                        ))
                        .tooltip("")
                        .id(format!("assistant-remove-attachment-{index}").into())
                        .enabled(!state.attachment_loader.busy() && !state.approval_busy)
                        .into_element(),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                );
            }
        }
        if state.attachment_loader.busy() {
            content = content.push(
                enz_text(tr("shell-assistant-loading-files"))
                    .size_px(ui_px(SMALL))
                    .into_element(),
            );
        }
        if let Some(running) = &state.running {
            let elapsed = state
                .now
                .unwrap_or(running.since)
                .saturating_duration_since(running.since)
                .as_secs();
            let phase = frame_clock_phase();
            let read = std::rc::Rc::clone(&phase);
            let base = palette.text;
            let activity = if running.loading_model {
                tr("shell-loading-model")
            } else {
                state.transcript.activity()
            };
            let label = enz_text(format!("{}…", activity.trim_end_matches('…')))
                .size_px(ui_px(SMALL))
                .color_resolved(move |_| {
                    let pulse = (read.get() * std::f32::consts::TAU / 1.6).sin() * 0.22 + 0.72;
                    Color {
                        a: base.a * pulse,
                        ..base
                    }
                });
            content = content.push(
                row![
                    enz_spinner().size(ui_px(12.0)).into_element(),
                    enz_frame_clock(label.into_element(), phase).into_element(),
                    space().width(Length::Fill),
                    enz_text(format!("{}:{:02}", elapsed / 60, elapsed % 60))
                        .size_px(ui_px(TINY))
                        .color(muted)
                        .into_element(),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        if bytes >= super::PROMPT_COUNT_THRESHOLD {
            let count = enzimos_shell::tr!(
                "shell-assistant-prompt-size",
                "used" => enzimos_shell::i18n::number(bytes.to_string()),
                "limit" => enzimos_shell::i18n::number(super::MAX_PROMPT_BYTES.to_string())
            );
            let notice: Element<'_, ShellMessage> = if too_long {
                enz_text(tr("shell-assistant-prompt-too-long"))
                    .size_px(ui_px(SMALL))
                    .color(palette.danger)
                    .wrap(true)
                    .width(Length::Fill)
                    .into_element()
            } else {
                space().width(Length::Fill).into()
            };
            content = content.push(
                row![
                    notice,
                    enz_text(count)
                        .size_px(ui_px(SMALL))
                        .color(if too_long { palette.danger } else { muted })
                        .into_element(),
                ]
                .spacing(12)
                .align_y(Alignment::Start),
            );
        }
        content.push(card).into()
    }
}

fn disclosure(open: bool, muted: Color) -> Element<'static, ShellMessage> {
    enz_icon(if open {
        "chevron-down"
    } else {
        "chevron-right"
    })
    .size(ui_px(12.0))
    .tint(muted)
    .into_element()
}

fn status_icon<'a>(
    status: ToolStatus,
    running: bool,
    palette: &Palette,
) -> Element<'a, ShellMessage> {
    match status {
        ToolStatus::Running if running => enz_spinner().size(ui_px(12.0)).into_element(),
        ToolStatus::Running | ToolStatus::Cancelled => enz_icon("square")
            .size(ui_px(10.0))
            .tint(palette.text_muted)
            .into_element(),
        ToolStatus::Done => enz_icon("check")
            .size(ui_px(12.0))
            .tint(palette.text_muted)
            .into_element(),
        ToolStatus::Failed => enz_icon("x")
            .size(ui_px(12.0))
            .tint(palette.danger)
            .into_element(),
    }
}

fn status_name(status: ToolStatus) -> &'static str {
    tr(match status {
        ToolStatus::Running => "shell-a11y-running",
        ToolStatus::Done => "shell-a11y-done",
        ToolStatus::Failed => "shell-a11y-failed",
        ToolStatus::Cancelled => "shell-a11y-stopped",
    })
}

fn failure<'a>(output: &str, palette: &Palette) -> Element<'a, ShellMessage> {
    container(
        enz_text(output.trim().to_owned())
            .size_px(ui_px(SMALL))
            .color(palette.text)
            .wrap(true)
            .into_element(),
    )
    .padding(Padding {
        left: 22.0,
        ..Padding::ZERO
    })
    .into()
}

fn call_details<'a>(call: &Call, inset: Color, muted: Color) -> Element<'a, ShellMessage> {
    // The raw tool name stays available here for anyone checking what ran.
    let mut detail = column![
        enz_text(call.tool.clone())
            .size_px(ui_px(TINY))
            .color(muted)
            .weight(Weight::Semibold)
            .into_element()
    ]
    .spacing(6);
    if !call.arguments.is_empty() {
        detail = detail.push(
            enz_code_block(call.arguments.clone())
                .show_header(false)
                .show_copy(false)
                .body_size(ui_px(TINY))
                .code_padding_x(0.0)
                .code_padding_y(0.0)
                .code_max_height(90.0)
                .into_element(),
        );
    }
    if call.status != ToolStatus::Failed && !call.output.is_empty() {
        detail = detail.push(
            enz_text(tr("shell-output"))
                .size_px(ui_px(TINY))
                .color(muted)
                .weight(Weight::Semibold)
                .into_element(),
        );
        detail = detail.push(
            enz_code_block(call.output.trim_end().to_owned())
                .show_header(false)
                .show_copy(false)
                .body_size(ui_px(TINY))
                .code_padding_x(0.0)
                .code_padding_y(0.0)
                .code_max_height(180.0)
                .into_element(),
        );
    }
    container(detail)
        .padding(Padding {
            top: 8.0,
            right: 10.0,
            bottom: 8.0,
            left: 10.0,
        })
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(inset.into()),
            border: iced::Border {
                radius: 8.0.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

/// Where a call's subject is, or the app or time when it has none.
fn call_place(call: &Call) -> String {
    match (&call.subject, &call.app) {
        (Some((_, place)), _) if !place.is_empty() => place.clone(),
        (_, Some(app)) => app.clone(),
        _ if call.millis > 0 => seconds(call.millis),
        _ => String::new(),
    }
}

// Consecutive calls fold into one line; expanding it lists what each worked
// on, and each opens its arguments and output.
fn tool_group<'a>(
    key: &str,
    calls: &[Call],
    open: bool,
    palette: &Palette,
    running: bool,
) -> Element<'a, ShellMessage> {
    let muted = palette.text_muted;
    let inset = mix(palette.surface, palette.text, 0.05);
    let summary = summarize(calls, running);
    let failed = (summary.failed > 0)
        .then(|| tr!("shell-assistant-tools-failed", "count" => summary.failed));
    let lead = if running && summary.status == ToolStatus::Running {
        enz_spinner().size(ui_px(13.0)).into_element()
    } else {
        enz_icon(summary.icon)
            .size(ui_px(15.0))
            .tint(muted)
            .into_element()
    };
    let line = row![
        lead,
        enz_text(summary.text.clone())
            .size_px(ui_px(ITEM))
            .color(muted)
            .ellipsis(iced::widget::text::Ellipsis::End)
            .into_element(),
    ]
    .push(failed.clone().map(|failed| {
        enz_text(failed)
            .size_px(ui_px(ITEM))
            .color(palette.danger)
            .into_element()
    }))
    .push(disclosure(open, muted))
    .spacing(7)
    .align_y(Alignment::Center);
    let name = match &failed {
        Some(failed) => format!("{}, {failed}", summary.text),
        None => format!("{}, {}", summary.text, status_name(summary.status)),
    };
    let heading = enz_pressable(
        container(line).width(Length::Fill).padding([4, 2]).into(),
        message(Message::Toggled(key.to_owned())),
    )
    .id(format!("assistant-expand-{key}").into())
    .style(PressableStyle::Plain)
    .semantics(
        enzui_core::semantics::Semantics::new(enzui_core::semantics::Role::Button)
            .label(name)
            .expanded(open),
    )
    .width(Length::Fill)
    .into_element();
    let mut body = column![heading].spacing(6);
    if !open {
        // A failure stays readable without opening the group.
        for call in calls
            .iter()
            .filter(|call| call.status == ToolStatus::Failed)
        {
            if !call.output.trim().is_empty() {
                body = body.push(failure(&call.output, palette));
            }
        }
    } else {
        let mut list = column![].spacing(2);
        for (index, call) in calls.iter().enumerate() {
            let failed = call.status == ToolStatus::Failed;
            let title = call
                .subject
                .as_ref()
                .map_or_else(|| call.label.clone(), |(name, _)| name.clone());
            let place = call_place(call);
            let mark = match call.status {
                ToolStatus::Done => None,
                status => Some(status_icon(status, running, palette)),
            };
            let entry = row![
                enz_icon(tool_icon(&call.tool))
                    .size(ui_px(15.0))
                    .tint(if failed { palette.danger } else { muted })
                    .into_element(),
                enz_text(title)
                    .size_px(ui_px(ITEM))
                    .single_line_elided()
                    .width(Length::Fill)
                    .into_element(),
                enz_text(place)
                    .size_px(ui_px(SMALL))
                    .color(muted)
                    .single_line_elided()
                    .text_max_width(150.0)
                    .into_element(),
            ]
            .push(mark)
            .spacing(9)
            .align_y(Alignment::Center);
            let label = match &call.app {
                Some(app) => format!("{app} {}, {}", call.label, status_name(call.status)),
                None => format!("{}, {}", call.label, status_name(call.status)),
            };
            list = list.push(
                enz_pressable(
                    container(entry).padding([5, 0]).into(),
                    message(Message::ToggledCall(key.to_owned(), index)),
                )
                .id(format!("assistant-expand-{key}-{index}").into())
                .style(PressableStyle::Plain)
                .semantics(
                    enzui_core::semantics::Semantics::new(enzui_core::semantics::Role::Button)
                        .label(label)
                        .expanded(call.open),
                )
                .width(Length::Fill)
                .into_element(),
            );
            if failed && !call.output.trim().is_empty() {
                list = list.push(failure(&call.output, palette));
            }
            if call.open {
                list = list.push(call_details(call, palette.surface, muted));
            }
        }
        body = body.push(well(list, inset));
    }
    container(body)
        .padding(Padding {
            bottom: 6.0,
            ..Padding::ZERO
        })
        .into()
}

/// What the request would change, line by line. Long values scroll and none
/// are left out: the last line says how many more there are.
/// An argument's own name, written as words: `due_date` reads "Due date".
fn argument_name(name: &str) -> String {
    let words = name.replace('_', " ");
    let mut letters = words.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

fn change_list<'a>(
    key: &str,
    changes: &[Change],
    open: bool,
    palette: &Palette,
) -> Element<'a, ShellMessage> {
    let muted = palette.text_muted;
    let value = |text: &str| {
        enz_text(text.to_owned())
            .size_px(ui_px(ITEM))
            .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
    };
    let shown = if open {
        changes.len()
    } else {
        changes.len().min(CHANGES)
    };
    let mut list = column![].spacing(8);
    for change in &changes[..shown] {
        list = list.push(match change {
            Change::Moved { from, to } => row![
                value(from)
                    .color(muted)
                    .width(Length::FillPortion(2))
                    .into_element(),
                enz_icon("arrow-right")
                    .size(ui_px(13.0))
                    .tint(muted)
                    .into_element(),
                value(to).width(Length::FillPortion(3)).into_element(),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            Change::Field { name, value: text } if name.is_empty() => {
                row![
                    value(text)
                        .font_role(enzui_theme::FontRole::Monospace)
                        .width(Length::Fill)
                        .into_element()
                ]
            }
            Change::Field { name, value: text } => row![
                value(&argument_name(name))
                    .color(muted)
                    .width(Length::FillPortion(1))
                    .into_element(),
                value(text).width(Length::FillPortion(3)).into_element(),
            ]
            .spacing(8),
        });
    }
    let list = enzui_widgets::max_height::MaxHeight::new(
        enzui_widgets::scrollable(list).height(Length::Shrink),
        if open { 260.0 } else { 140.0 },
    );
    let more = (changes.len() > CHANGES).then(|| {
        let label = if open {
            tr("shell-assistant-changes-fewer").to_owned()
        } else {
            tr!("shell-assistant-changes-more", "count" => changes.len() - shown)
        };
        enz_pressable(
            row![
                enz_text(label.clone())
                    .size_px(ui_px(SMALL))
                    .color(muted)
                    .into_element(),
                disclosure(open, muted)
            ]
            .spacing(5)
            .align_y(Alignment::Center)
            .into(),
            message(Message::Toggled(key.to_owned())),
        )
        .id(format!("assistant-expand-{key}").into())
        .style(PressableStyle::Plain)
        .semantics(
            enzui_core::semantics::Semantics::new(enzui_core::semantics::Role::Button)
                .label(label)
                .expanded(open),
        )
        .width(Length::Shrink)
        .into_element()
    });
    column![Element::from(list)].push(more).spacing(8).into()
}

fn next_icon(kind: &str) -> &'static str {
    match kind {
        "calendar" => "calendar-plus",
        "mail" => "mail",
        "message" => "message-circle",
        "file" => "file-text",
        "folder" => "folder-open",
        "photo" => "image",
        "search" => "search",
        "web" => "globe",
        "map" => "map",
        "settings" => "sliders-horizontal",
        "edit" => "pen-line",
        "undo" => "undo-2",
        _ => "corner-down-right",
    }
}

/// The model's ideas for the next request.
fn next_prompts<'a>(prompts: &[(String, String)], palette: &Palette) -> Element<'a, ShellMessage> {
    let fill = mix(palette.surface, palette.text, 0.06);
    let chips = prompts.iter().enumerate().map(|(index, (kind, text))| {
        let label = row![
            enz_icon(next_icon(kind))
                .size(ui_px(14.0))
                .tint(palette.text_muted)
                .into_element(),
            enz_text(text.clone())
                .size_px(ui_px(ITEM))
                .weight(Weight::Medium)
                .into_element(),
        ]
        .spacing(7)
        .align_y(Alignment::Center);
        let chip = enz_pressable(
            container(label).padding([7, 12]).into(),
            message(Message::Suggestion(text.clone())),
        )
        .id(format!("assistant-next-{index}").into())
        .aria_label(text.clone())
        .style(PressableStyle::Plain)
        .radius(16.0)
        .padding(0)
        .width(Length::Shrink)
        .into_element();
        container(chip)
            .style(move |_| container::Style {
                background: Some(fill.into()),
                border: iced::Border::default().rounded(16.0),
                ..Default::default()
            })
            .into()
    });
    container(
        iced::widget::Row::with_children(chips)
            .spacing(8)
            .wrap()
            .vertical_spacing(8),
    )
    .padding(Padding {
        top: 2.0,
        bottom: 12.0,
        ..Padding::ZERO
    })
    .into()
}

fn assistant_row<'a>(
    row: &Row,
    palette: &Palette,
    running: bool,
    index: u64,
    last: bool,
    can_revise: bool,
    can_switch_default: bool,
) -> Element<'a, ShellMessage> {
    let muted = palette.text_muted;
    let inset = mix(palette.surface, palette.text, 0.06);
    let key = row.key.clone();
    let element: Element<'a, ShellMessage> = match &row.body {
        Body::User {
            text,
            steering,
            attachments,
        } => {
            let files = (!attachments.is_empty()).then(|| {
                enz_text(attachments.join(" · "))
                    .size_px(ui_px(SMALL))
                    .color(muted)
                    .wrap(true)
                    .into_element()
            });
            if *steering {
                // Said while the answer was running: part of the turn, not a new one.
                container(
                    row![
                        enz_icon("corner-down-right")
                            .size(ui_px(13.0))
                            .tint(muted)
                            .into_element(),
                        column![
                            enz_text(text.clone())
                                .size_px(ui_px(ITEM))
                                .weight(Weight::Medium)
                                .wrap(true)
                                .into_element()
                        ]
                        .push(files)
                        .spacing(3),
                    ]
                    .spacing(7),
                )
                .padding([6, 0])
                .into()
            } else {
                let long = text.chars().count() > HEADING;
                let heading = column![
                    enz_text(text.clone())
                        .size_px(ui_px(BODY))
                        .weight(if long {
                            Weight::Medium
                        } else {
                            Weight::Semibold
                        })
                        .wrap(true)
                        .into_element(),
                ]
                .push(files)
                .spacing(4);
                let divider =
                    (index > 0).then(|| {
                        let line = mix(palette.surface, palette.text, 0.1);
                        container(container(space().width(Length::Fill).height(1)).style(
                            move |_| container::Style {
                                background: Some(line.into()),
                                ..Default::default()
                            },
                        ))
                        .padding(Padding {
                            top: 4.0,
                            bottom: 16.0,
                            ..Padding::ZERO
                        })
                    });
                container(column![].push(divider).push(heading))
                    .padding(Padding {
                        top: 4.0,
                        bottom: 10.0,
                        ..Padding::ZERO
                    })
                    .width(Length::Fill)
                    .into()
            }
        }
        Body::Markdown { text, blocks, .. } => container(
            enz_markdown_blocks(blocks.get_or_init(|| markdown::parse(text)).clone())
                .body_size(ui_px(BODY))
                .heading_scale(1.0)
                .line_height_multiple(1.5)
                .block_spacing(10.0)
                .on_link_clicked(|url| message(Message::Link(url)))
                .into_element(),
        )
        .padding(Padding {
            top: 2.0,
            bottom: 8.0,
            right: 2.0,
            ..Padding::ZERO
        })
        .width(Length::Fill)
        .into(),
        Body::Image { alt, picture, path } => {
            let room = picture.shown();
            let picture: Element<'a, ShellMessage> = match (&picture.pixels, room) {
                (Pixels::Ready(handle), Some(room)) => container(
                    iced::widget::image(handle.clone())
                        .width(Length::Fixed(room.width))
                        .height(Length::Fixed(room.height))
                        .border_radius(10.0),
                )
                .into(),
                (Pixels::Missing, _) => {
                    let text = enz_text(tr!("shell-image-unavailable-2", "arg0" => path.clone()))
                        .size_px(ui_px(SMALL))
                        .color(muted)
                        .into_element();
                    match room {
                        Some(room) => container(text).height(Length::Fixed(room.height)).into(),
                        None => text,
                    }
                }
                (_, room) => {
                    let room = room.unwrap_or(Size::new(120.0, 10.0));
                    let fill = mix(palette.surface, palette.text, 0.06);
                    container(space())
                        .width(Length::Fixed(room.width))
                        .height(Length::Fixed(room.height))
                        .style(move |_| container::Style {
                            background: Some(fill.into()),
                            border: iced::Border {
                                radius: 10.0.into(),
                                ..iced::Border::default()
                            },
                            ..container::Style::default()
                        })
                        .into()
                }
            };
            let mut column = column![picture].spacing(4);
            if !alt.is_empty() {
                column = column.push(
                    enz_text(alt.clone())
                        .size_px(ui_px(TINY))
                        .color(muted)
                        .into_element(),
                );
            }
            container(column)
                .padding(Padding {
                    top: 2.0,
                    bottom: 8.0,
                    ..Padding::ZERO
                })
                .into()
        }
        Body::Card(card) => {
            super::card::view(card, &key, palette, |open| message(Message::OpenCard(open)))
        }
        Body::Thought { text, millis, live } => {
            let label = if *live {
                tr("shell-thinking").to_owned()
            } else {
                tr!("shell-thought-for", "arg0" => seconds(*millis))
            };
            let heading = enz_pressable(
                row![
                    enz_icon("brain")
                        .size(ui_px(14.0))
                        .tint(muted)
                        .into_element(),
                    enz_text(label)
                        .size_px(ui_px(SMALL))
                        .color(muted)
                        .into_element(),
                    disclosure(row.open, muted),
                    space().width(Length::Fill)
                ]
                .spacing(6)
                .align_y(Alignment::Center)
                .into(),
                message(Message::Toggled(key.clone())),
            )
            .id(format!("assistant-expand-{key}").into())
            .style(PressableStyle::Plain)
            .into_element();
            let mut column = column![container(heading).align_left(Length::Fill)].spacing(4);
            if row.open {
                column = column.push(
                    container(
                        enz_text(text.clone())
                            .size_px(ui_px(SMALL))
                            .color(muted)
                            .wrap(true)
                            .into_element(),
                    )
                    .padding(Padding {
                        top: 6.0,
                        right: 10.0,
                        bottom: 6.0,
                        left: 10.0,
                    })
                    .width(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(inset.into()),
                        border: iced::Border {
                            radius: 8.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
                );
            }
            container(column)
                .padding(Padding {
                    top: 1.0,
                    bottom: 3.0,
                    ..Padding::ZERO
                })
                .into()
        }
        Body::Tools { calls } => tool_group(&key, calls, row.open, palette, running),
        Body::Approval {
            tool,
            title,
            changes,
            decision,
            once_only,
            this_request,
            reason,
            target,
            shown,
            deadline,
            ..
        } => {
            let mut card = column![
                row![
                    enz_icon("shield-alert")
                        .size(ui_px(18.0))
                        .tint(palette.tone_warning_fg)
                        .into_element(),
                    enz_text(title.clone())
                        .size_px(ui_px(15.0))
                        .weight(Weight::Semibold)
                        .wrap(true)
                        .width(Length::Fill)
                        .into_element(),
                ]
                .spacing(9)
                .align_y(Alignment::Center),
            ]
            .spacing(10);
            if !reason.is_empty() {
                // The harness explains its approval policy in English; show its known
                // reasons in the selected language.
                let reason = match reason.as_str() {
                    "This conversation contains outside content. Review this action before it runs." => {
                        tr("shell-agent-outside-action-reason").to_owned()
                    }
                    "This conversation contains outside content. Opening this URL can send information to the website." => {
                        tr("shell-agent-outside-fetch-reason").to_owned()
                    }
                    "Reading this file sends its contents to the selected online provider." => {
                        tr("shell-agent-online-read-reason").to_owned()
                    }
                    other => other.to_owned(),
                };
                card = card.push(
                    enz_text(reason)
                        .size_px(ui_px(SMALL))
                        .color(muted)
                        .wrap(true)
                        .into_element(),
                );
            }
            // The whole destination stays visible: the harness caps its length, and a
            // clipped tail could hide where the data goes.
            if !target.is_empty() {
                card = card.push(well(
                    enz_text(target.clone())
                        .size_px(ui_px(SMALL))
                        .font_role(enzui_theme::FontRole::Monospace)
                        .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                        .width(Length::Fill)
                        .into_element(),
                    palette.surface,
                ));
            }
            if tool == "screenshot" {
                card = card.push(
                    enz_text(tr("shell-agent-screenshot-approval-detail"))
                        .size_px(ui_px(SMALL))
                        .color(muted)
                        .wrap(true)
                        .into_element(),
                );
            } else if !changes.is_empty() {
                card = card.push(well(
                    change_list(&key, changes, row.open, palette),
                    palette.surface,
                ));
            }
            // A flagged command is refused when nobody answers; the card says when.
            if let Some(deadline) = deadline
                && *decision == Decision::Pending
            {
                let left = deadline
                    .saturating_duration_since(std::time::Instant::now())
                    .as_secs_f32()
                    .ceil() as u64;
                card = card.push(
                    row![
                        enz_icon("timer")
                            .size(ui_px(13.0))
                            .tint(palette.warning)
                            .into_element(),
                        enz_text(tr!("shell-agent-command-countdown", "seconds" => left))
                            .size_px(ui_px(SMALL))
                            .color(palette.text)
                            .into_element(),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                );
            }
            let footer: Element<'a, ShellMessage> = match decision {
                Decision::Pending | Decision::Sending(_) => {
                    // Past its deadline the harness has already refused the request.
                    let expired =
                        deadline.is_some_and(|deadline| deadline <= std::time::Instant::now());
                    let idle = *decision == Decision::Pending && !expired;
                    // Like the system consent dialogs, a card that has just appeared ignores
                    // a click or key meant for whatever was under the pointer or focus.
                    let armed = idle && shown.elapsed() >= enzimos_shell::arm_delay::ARM_DELAY;
                    let session = (!*once_only && tool != "screenshot").then(|| {
                        enz_button(
                            tr(if *this_request {
                                "shell-agent-allow-this-for-session"
                            } else {
                                "shell-agent-allow-for-session"
                            }),
                            message(Message::Decide(key.clone(), true, true)),
                        )
                        .id(format!("assistant-allow-session-{key}").into())
                        .kind(ButtonKind::Secondary)
                        .size(ButtonSize::Sm)
                        .enabled(armed)
                        .into_element()
                    });
                    row![
                        enz_button(
                            tr(if tool == "screenshot" {
                                "shell-agent-allow-screenshots"
                            } else {
                                "shell-allow-once"
                            }),
                            message(Message::Decide(key.clone(), true, false))
                        )
                        .id(format!("assistant-allow-once-{key}").into())
                        .kind(ButtonKind::Accent)
                        .size(ButtonSize::Sm)
                        .enabled(armed)
                        .into_element(),
                    ]
                    .push(session)
                    .push(space().width(Length::Fill))
                    .push(
                        enz_button(
                            tr("shell-deny"),
                            message(Message::Decide(key.clone(), false, false)),
                        )
                        .id(format!("assistant-deny-{key}").into())
                        .kind(ButtonKind::Quiet)
                        .size(ButtonSize::Sm)
                        .enabled(idle)
                        .into_element(),
                    )
                    .spacing(8)
                    .into()
                }
                Decision::Allowed => row![
                    enz_icon("check")
                        .size(ui_px(13.0))
                        .tint(palette.success)
                        .into_element(),
                    enz_text(enzimos_shell::i18n::tr("shell-allowed"))
                        .size_px(ui_px(SMALL))
                        .color(muted)
                        .into_element()
                ]
                .spacing(5)
                .align_y(Alignment::Center)
                .into(),
                Decision::Denied => row![
                    enz_icon("x").size(ui_px(13.0)).tint(muted).into_element(),
                    enz_text(enzimos_shell::i18n::tr("shell-denied"))
                        .size_px(ui_px(SMALL))
                        .color(muted)
                        .into_element()
                ]
                .spacing(5)
                .align_y(Alignment::Center)
                .into(),
                Decision::TimedOut => row![
                    enz_icon("x").size(ui_px(13.0)).tint(muted).into_element(),
                    enz_text(tr("shell-agent-command-timed-out"))
                        .size_px(ui_px(SMALL))
                        .color(muted)
                        .into_element()
                ]
                .spacing(5)
                .align_y(Alignment::Center)
                .into(),
                Decision::Closed => enz_text(tr("shell-no-longer-needed"))
                    .size_px(ui_px(SMALL))
                    .color(muted)
                    .into_element(),
            };
            card = card.push(footer);
            container(
                container(card)
                    .padding(14)
                    .width(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(inset.into()),
                        border: iced::Border {
                            radius: 14.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
            )
            .padding(Padding {
                top: 4.0,
                bottom: 12.0,
                ..Padding::ZERO
            })
            .into()
        }
        Body::Note { text, error } => {
            let line = row![
                enz_icon(if *error { "circle-alert" } else { "square" })
                    .size(ui_px(14.0))
                    .tint(if *error { palette.danger } else { muted })
                    .into_element(),
                enz_text(text.clone())
                    .size_px(ui_px(SMALL))
                    .color(if *error { palette.text } else { muted })
                    .wrap(true)
                    .into_element(),
            ]
            .spacing(6)
            .align_y(Alignment::Center);
            let mut column = column![line].spacing(6);
            if *error && !running && last {
                let mut actions = row![
                    enz_button(tr("shell-try-again"), message(Message::Retry))
                        .id("assistant-retry".into())
                        .kind(ButtonKind::Secondary)
                        .size(ButtonSize::Sm)
                        .icon("rotate-ccw")
                        .into_element()
                ]
                .spacing(6);
                if let Some(page) = enzimos_shell::agent_harness::turn_error_settings(text) {
                    actions = actions.push(
                        enz_button(
                            tr("shell-assistant-open-local-ai"),
                            message(Message::OpenSettings(page)),
                        )
                        .id("assistant-open-local-ai".into())
                        .kind(ButtonKind::Secondary)
                        .size(ButtonSize::Sm)
                        .icon("settings")
                        .into_element(),
                    );
                }
                if can_switch_default && text == tr("shell-assistant-local-model-out-of-memory") {
                    actions = actions.push(
                        enz_button(
                            tr("ai-model-switch-default"),
                            message(Message::Models(super::models::Message::SwitchToDefault)),
                        )
                        .id("assistant-switch-default-model".into())
                        .kind(ButtonKind::Secondary)
                        .size(ButtonSize::Sm)
                        .into_element(),
                    );
                }
                column = column.push(container(actions).padding(Padding {
                    left: 20.0,
                    ..Padding::ZERO
                }));
            }
            container(column)
                .padding(Padding {
                    top: 4.0,
                    bottom: 8.0,
                    ..Padding::ZERO
                })
                .into()
        }
        Body::Meta { status, reply } => {
            let mut line = row![].spacing(4).align_y(Alignment::Center);
            if let Some(status) = status {
                line = line.push(
                    enz_text(status.label())
                        .size_px(ui_px(TINY))
                        .color(muted)
                        .into_element(),
                );
            }
            if !reply.is_empty() {
                line = line.push(
                    enz_toolbar_icon("copy", message(Message::Copy(reply.clone())))
                        .size(22.0, 13.0)
                        .aria_label(tr("shell-copy-the-reply"))
                        .tooltip("")
                        .id(format!("assistant-copy-{key}").into())
                        .into_element(),
                );
            }
            if last && can_revise {
                for (icon, label, event, id) in [
                    (
                        "rotate-ccw",
                        tr("shell-assistant-regenerate"),
                        Message::Regenerate,
                        "assistant-regenerate",
                    ),
                    (
                        "pencil",
                        tr("shell-assistant-edit-last"),
                        Message::EditLast,
                        "assistant-edit-last",
                    ),
                ] {
                    line = line.push(
                        enz_toolbar_icon(icon, message(event))
                            .size(22.0, 13.0)
                            .aria_label(label)
                            .tooltip(label)
                            .id(id.into())
                            .into_element(),
                    );
                }
            }
            container(line)
                .padding(Padding {
                    bottom: 10.0,
                    ..Padding::ZERO
                })
                .into()
        }
        Body::Next { prompts } => next_prompts(prompts, palette),
    };
    container(element).width(Length::Fill).into()
}

/// A calm line above the composer while on-device AI is set up, with its
/// progress; a failure offers to try again or open AI settings.
fn assistant_readiness<'a>(
    readiness: &Readiness,
    catalog_unavailable: bool,
    palette: &Palette,
) -> Element<'a, ShellMessage> {
    let muted = palette.text_muted;
    let line = |text: String| {
        enz_text(text)
            .size_px(ui_px(SMALL))
            .color(muted)
            .wrap(true)
            .into_element()
    };
    let (text, fraction) = match readiness {
        Readiness::NeedsModel | Readiness::Failed(_) => {
            let (title, action, detail) = if let Readiness::Failed(reason) = readiness {
                (
                    "shell-assistant-setup-failed",
                    "shell-assistant-retry-download",
                    Some(reason.as_str()),
                )
            } else if catalog_unavailable {
                (
                    "shell-assistant-needs-model",
                    "shell-retry",
                    Some(tr("shell-model-catalog-network")),
                )
            } else {
                ("shell-assistant-needs-model", "shell-download", None)
            };
            return column![
                row![
                    enz_icon("cloud-off")
                        .size(ui_px(14.0))
                        .tint(muted)
                        .into_element(),
                    line(tr(title).to_owned()),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                detail.map(|reason| enz_text(reason.to_owned())
                    .size_px(ui_px(SMALL))
                    .color(palette.text_subtle)
                    .wrap(true)
                    .into_element()),
                row![
                    enz_button(tr(action), message(Message::RetryDownloads))
                        .kind(ButtonKind::Secondary)
                        .size(ButtonSize::Sm)
                        .id("assistant-retry-download".into())
                        .into_element(),
                    enz_button(
                        tr("shell-assistant-open-ai-settings"),
                        message(Message::OpenSettings("ai/chat")),
                    )
                    .kind(ButtonKind::Quiet)
                    .size(ButtonSize::Sm)
                    .id("assistant-open-ai-settings".into())
                    .into_element(),
                ]
                .spacing(6),
            ]
            .spacing(6)
            .into();
        }
        Readiness::Downloading { percent } => (
            tr!("shell-assistant-getting-ready-download", "percent" => percent.to_string()),
            Some(f32::from(*percent) / 100.0),
        ),
        Readiness::Optimizing { step, total } => (
            tr("shell-assistant-getting-ready-optimize").to_owned(),
            Some(*step as f32 / (*total).max(1) as f32),
        ),
        Readiness::Preparing | Readiness::Ready => {
            (tr("shell-assistant-getting-ready").to_owned(), None)
        }
    };
    let bar = match fraction {
        Some(fraction) => enzui_widgets::progress_bar::enz_progress_bar(fraction),
        None => enzui_widgets::progress_bar::enz_progress_bar_sampled(enzui_widgets::gauge::Sampled::Unsampled).busy(true),
    };
    column![
        row![
            enz_icon("ai.assistant")
                .size(ui_px(14.0))
                .tint(muted)
                .into_element(),
            line(text),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
        bar.bar_height(3.0).into_element(),
    ]
    .spacing(6)
    .into()
}
