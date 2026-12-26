use super::{
    Alignment, ApprovalMode, ButtonKind, ButtonSize, Color, Element, Length, Message, Palette,
    PressableStyle, Screenshots, Shell, ShellMessage, Weight, enz_button, enz_icon, enz_pressable,
    enz_text, message, mix, tr,
};
use enzimos_shell::{agent_accounts, agent_harness::terminal::Action};
use enzui_theme::text_scale::ui_px;
use enzui_widgets::{
    popover::enz_popover,
    toggle::{ToggleSize, enz_toggle},
};
use iced::widget::{column, container, row, space};

type Item = Element<'static, ShellMessage>;

pub(super) fn short_label(mode: ApprovalMode) -> &'static str {
    match mode {
        ApprovalMode::Ask => tr("shell-agent-ask-short"),
        ApprovalMode::WorkspaceEdits => tr("shell-agent-edits-short"),
        ApprovalMode::AllowAll => mode.label(),
    }
}

fn name(mode: ApprovalMode) -> &'static str {
    if mode == ApprovalMode::WorkspaceEdits {
        tr("shell-agent-edits")
    } else {
        short_label(mode)
    }
}

fn symbol(mode: ApprovalMode) -> &'static str {
    match mode {
        ApprovalMode::Ask => "shield-check",
        ApprovalMode::WorkspaceEdits => "file-pen",
        ApprovalMode::AllowAll => "shield-alert",
    }
}

/// An agent program runs commands and edits files itself, so a level covers more for it.
fn detail(mode: ApprovalMode, agent: Option<&str>) -> &'static str {
    match (mode, agent) {
        (ApprovalMode::Ask, None) => tr("shell-agent-ask-detail"),
        (ApprovalMode::WorkspaceEdits, None) => tr("shell-agent-edits-detail"),
        (ApprovalMode::AllowAll, None) => tr("shell-agent-all-detail"),
        (ApprovalMode::Ask, Some("agent-codex")) => tr("shell-agent-ask-detail-codex"),
        (ApprovalMode::Ask, Some(_)) => tr("shell-agent-ask-detail-program"),
        (ApprovalMode::WorkspaceEdits, Some("agent-codex")) => tr("shell-agent-edits-detail-codex"),
        (ApprovalMode::WorkspaceEdits, Some(_)) => tr("shell-agent-edits-detail-program"),
        (ApprovalMode::AllowAll, Some(_)) => tr("shell-agent-all-detail-program"),
    }
}

fn text(label: impl Into<String>, size: f32, color: Color, bold: bool) -> Item {
    enz_text(label.into())
        .size_px(ui_px(size))
        .wrap(true)
        .weight(if bold {
            Weight::Semibold
        } else {
            Weight::Normal
        })
        .color(color)
        .into_element()
}
fn icon(name: &'static str, size: f32, c: Color) -> Item {
    enz_icon(name).size(ui_px(size)).tint(c).into_element()
}
fn fill(bg: Color, radius: f32) -> container::Style {
    container::Style {
        background: Some(bg.into()),
        border: iced::Border::default().rounded(radius),
        ..Default::default()
    }
}
fn rule(p: &Palette) -> Item {
    let edge = Color {
        a: 0.5,
        ..p.field_border
    };
    container(space())
        .width(Length::Fill)
        .height(1)
        .style(move |_| fill(edge, 0.))
        .into()
}

impl Shell {
    pub(super) fn permission_trigger(&self, p: &Palette) -> Item {
        let s = &self.assistant;
        let mode = s.approval_mode;
        let open = s.choosing_approval;
        let ink = match mode {
            ApprovalMode::Ask => p.accent,
            ApprovalMode::WorkspaceEdits => p.warning,
            ApprovalMode::AllowAll => p.danger,
        };
        let bg = if open || mode != ApprovalMode::Ask {
            mix(p.field, ink, 0.12)
        } else {
            iced::Color::TRANSPARENT
        };
        let line = row![
            icon(
                symbol(mode),
                15.,
                if mode == ApprovalMode::Ask {
                    p.text
                } else {
                    ink
                }
            ),
            text(
                short_label(mode),
                12.,
                if mode == ApprovalMode::AllowAll {
                    p.danger
                } else {
                    p.text
                },
                false
            ),
            icon(
                if open { "chevron-up" } else { "chevron-down" },
                10.,
                p.text_muted
            )
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        let trigger = enz_pressable(
            container(line)
                .padding([0, 9])
                .center_y(ui_px(28.))
                .style(move |_| fill(bg, ui_px(14.)))
                .into(),
            message(Message::ShowApprovals(!open)),
        )
        .id("assistant-approval-policy".into())
        .width(Length::Shrink)
        .radius(ui_px(14.))
        .enabled(!s.approval_busy && s.running.is_none())
        .aria_label(format!(
            "{}, {}, {}",
            tr("shell-agent-chat-permissions"),
            name(mode),
            if open {
                tr("shell-agent-permissions-open")
            } else {
                tr("shell-agent-permissions-closed")
            }
        ))
        .style(PressableStyle::Plain)
        .into_element();
        let panel = open.then(|| {
            let content = if s.confirming() {
                self.permission_confirmation(p)
            } else {
                self.permission_menu(p)
            };
            let height = s.panel.as_ref().map_or(440., |pane| {
                (pane.layout.body.height - 150.).clamp(170., 480.)
            });
            enzui_widgets::max_height::MaxHeight::new(
                enzui_widgets::scrollable(content).height(Length::Shrink),
                height,
            )
            .into()
        });
        enz_popover(container(trigger), panel, || {
            message(Message::ShowApprovals(false))
        })
        .scope("assistant-permissions".into())
        .label(tr("shell-agent-chat-permissions"))
        .side(enzui_core::placement::Side::Top)
        .alignment(enzui_core::placement::Alignment::Start)
        .width((self.assistant_body_width() - 44.).clamp(180., 356.))
        .padding(10.)
        .into_element()
    }

    fn permission_confirmation(&self, p: &Palette) -> Item {
        let agent = self.assistant.agent();
        let name = agent.as_deref().and_then(agent_accounts::name);
        let (title, warning, confirm, action, id) = match self.assistant.pending_mode {
            Some(ApprovalMode::WorkspaceEdits) => (
                tr("shell-agent-edits-title"),
                match name {
                    Some(name) if agent.as_deref() == Some("agent-codex") => {
                        tr!("shell-agent-edits-warning-codex", "agent" => name)
                    }
                    Some(name) => tr!("shell-agent-edits-warning-program", "agent" => name),
                    None => tr("shell-agent-edits-warning").to_owned(),
                },
                tr("shell-agent-confirm-edits"),
                Message::ConfirmApproval(ApprovalMode::WorkspaceEdits),
                "assistant-confirm-edits",
            ),
            Some(ApprovalMode::AllowAll) => (
                tr("shell-agent-all-title"),
                name.map_or_else(
                    || {
                        format!(
                            "{} {}",
                            tr("shell-agent-allow-all-warning"),
                            tr("shell-agent-all-terminal")
                        )
                    },
                    |name| tr!("shell-agent-all-warning-program", "agent" => name),
                ),
                tr("shell-agent-confirm-allow-all"),
                Message::ConfirmApproval(ApprovalMode::AllowAll),
                "assistant-confirm-allow-all",
            ),
            _ => (
                tr("shell-agent-terminal"),
                tr("shell-agent-terminal-warning").to_owned(),
                tr("shell-agent-terminal-confirm"),
                Message::Terminal(self.assistant.terminal.confirm_action()),
                "assistant-terminal-confirm",
            ),
        };
        let cancel = if self.assistant.terminal.confirming() {
            Message::Terminal(Action::Cancel)
        } else {
            Message::ShowApprovals(false)
        };
        let buttons = row![
            enz_button(tr("shell-cancel"), message(cancel))
                .aria_label(format!("{}, {title}. {warning}", tr("shell-cancel")))
                .id("assistant-approval-cancel".into())
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .into_element(),
            enz_button(confirm, message(action))
                .id(id.into())
                .kind(ButtonKind::Destructive)
                .size(ButtonSize::Sm)
                .enabled(
                    !self.assistant.terminal.confirming()
                        || (self.assistant.terminal.armed()
                            && self.assistant.terminal_blocked().is_none())
                )
                .into_element()
        ]
        .spacing(8)
        .wrap();
        container(
            column![
                row![
                    icon("triangle-alert", 17., p.danger),
                    text(title, 14., p.text, true)
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                text(warning, 13., p.text, false),
                container(buttons).align_right(Length::Fill)
            ]
            .spacing(12),
        )
        .padding(6)
        .into()
    }

    fn permission_menu(&self, p: &Palette) -> Item {
        let s = &self.assistant;
        let header = row![
            text(tr("shell-agent-chat-permissions"), 14., p.text, true),
            space().width(Length::Fill),
            text(
                tr("shell-agent-permissions-scope"),
                11.,
                p.text_muted,
                false
            )
        ]
        .align_y(Alignment::Center);
        let mut body = column![container(header).padding([5, 8])].spacing(3);
        for mode in ApprovalMode::ALL {
            body = body.push(self.permission_option(mode, p));
        }
        body = body.push(rule(p)).push(self.screenshot_choices(p));
        if s.session.is_some() && enzimos_shell::desktop_session::mode().managed() {
            body = body.push(
                enz_button(
                    tr("shell-assistant-control-allow"),
                    message(Message::AllowDesktopControl),
                )
                .id("assistant-desktop-control".into())
                .kind(ButtonKind::Quiet)
                .size(ButtonSize::Sm)
                .enabled(!s.desktop_control_pending && !s.approval_busy)
                .into_element(),
            );
        }
        if s.agent().is_none() {
            body = body.push(rule(p)).push(self.terminal_row(p));
            if let Some(error) = &s.terminal_error {
                body = body.push(text(error, 12., p.danger, false));
            }
        }
        body.into()
    }

    fn permission_option(&self, mode: ApprovalMode, p: &Palette) -> Item {
        let picked = mode == self.assistant.approval_mode;
        let detail = detail(mode, self.assistant.agent().as_deref());
        let ink = if mode == ApprovalMode::AllowAll {
            p.danger
        } else {
            p.text
        };
        let accent = p.accent;
        let mut label = row![text(name(mode), 13., ink, true)]
            .spacing(7)
            .align_y(Alignment::Center);
        let mut aria = name(mode).to_owned();
        if picked {
            aria.push_str(", ");
            aria.push_str(tr("shell-selected"));
        }
        if mode == ApprovalMode::Ask {
            label = label.push(
                container(text(tr("shell-recommended"), 10.5, accent, true))
                    .padding([1, 5])
                    .style(move |_| fill(Color { a: 0.11, ..accent }, 6.)),
            );
            aria.push_str(", ");
            aria.push_str(tr("shell-recommended"));
        }
        let line = row![
            icon(symbol(mode), 17., ink),
            column![label.wrap(), text(detail, 12., p.text_muted, false)]
                .spacing(2)
                .width(Length::Fill),
            if picked {
                icon("check", 15., accent)
            } else {
                space().width(15).into()
            }
        ]
        .spacing(9)
        .align_y(Alignment::Center);
        let bg = if picked {
            p.accent_soft
        } else {
            Color::TRANSPARENT
        };
        let cell = container(line)
            .width(Length::Fill)
            .padding([8, 8])
            .style(move |_| fill(bg, 9.));
        enz_pressable(cell.into(), message(Message::ChooseApproval(mode)))
            .id(format!("assistant-approval-{}", mode.wire()).into())
            .aria_label(format!("{aria}. {detail}"))
            .enabled(!self.assistant.approval_busy)
            .width(Length::Fill)
            .style(PressableStyle::Plain)
            .radius(9.)
            .into_element()
    }

    fn screenshot_choices(&self, p: &Palette) -> Item {
        let s = &self.assistant;
        let mut controls = row![].spacing(4).align_y(Alignment::Center);
        for access in Screenshots::ALL {
            let active = s.screenshots == access;
            let bg = if active {
                p.surface_alt
            } else {
                Color::TRANSPARENT
            };
            let label = match access {
                Screenshots::Off => tr("shell-off"),
                Screenshots::Text => tr("shell-agent-screenshots-summary-short"),
                Screenshots::Vision => tr("shell-agent-screenshots-image-short"),
            };
            let control = enz_pressable(
                container(text(
                    label,
                    11.5,
                    if active { p.text } else { p.text_muted },
                    active,
                ))
                .padding([4, 7])
                .style(move |_| fill(bg, 12.))
                .into(),
                message(Message::ChooseScreenshots(access)),
            )
            .id(format!("assistant-screenshot-policy-{}", access.wire()).into())
            .aria_label(if active {
                format!("{}, {}", access.label(), tr("shell-selected"))
            } else {
                access.label().to_owned()
            })
            .style(PressableStyle::Plain)
            .width(Length::Shrink)
            .enabled(!s.approval_busy)
            .into_element();
            controls = controls.push(enzui_widgets::tooltip::enz_tooltip(
                control,
                tr("shell-agent-screenshots-caption"),
                iced::widget::tooltip::Position::Top,
            ));
        }
        let label = row![
            icon("camera", 14., p.text_muted),
            text(tr("shell-screenshots"), 12., p.text, true),
        ]
        .spacing(4)
        .align_y(Alignment::Center);
        let controls = container(controls.wrap()).align_right(Length::Fill);
        // Large text in a narrow panel leaves no room for both on one row.
        let choices: Item = if self.assistant_body_width() < ui_px(300.) {
            column![label, controls].spacing(4).into()
        } else {
            row![label, controls]
                .spacing(4)
                .align_y(Alignment::Center)
                .into()
        };
        container(choices).padding([1, 6]).into()
    }

    fn terminal_row(&self, p: &Palette) -> Item {
        let s = &self.assistant;
        let blocked = s.terminal_blocked();
        let description = blocked.unwrap_or_else(|| tr("shell-agent-terminal-scope"));
        let title = tr("shell-agent-terminal-short");
        let toggle = enz_toggle(s.terminal.enabled(), "", |on| {
            message(Message::Terminal(Action::Switch(on)))
        })
        .id("assistant-command-access".into())
        .aria_label(format!("{title}. {description}"))
        .size(ToggleSize::Sm)
        .enabled(blocked.is_none() && !s.terminal_busy && !s.approval_busy)
        .into_element();
        container(
            row![
                icon("terminal", 17., p.text),
                column![
                    text(title, 13., p.text, true),
                    text(description, 12., p.text_muted, false)
                ]
                .width(Length::Fill)
                .spacing(2),
                toggle
            ]
            .spacing(9)
            .align_y(Alignment::Center),
        )
        .padding([6, 8])
        .into()
    }
}
