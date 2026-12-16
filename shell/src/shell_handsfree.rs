//! The hands-free voice pill: what was heard, what is happening, and Stop.
use super::{Message, Shell, window_settings};
use enzui_core::live_region::Announcement;
use enzui_shell::{
    compositor::ControlGeometry,
    desktop_control::handsfree::{self, Control, Phase, Status},
};
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    icon::enz_icon,
    semantics_container::SemanticsContainer,
    text::{TextSize, enz_text},
};
use iced::futures::SinkExt as _;
use iced::widget::{column, container, row};
use iced::{Alignment, Element, Length, Subscription, Task, window};

const CLASS: &str = "dev.enzui.HandsFree";

#[derive(Default)]
pub(super) struct HandsFree {
    status: Status,
    window: Option<window::Id>,
    placing: bool,
}

impl HandsFree {
    pub(super) fn owns(&self, id: window::Id) -> bool {
        self.window == Some(id)
    }
}

#[derive(Clone, Debug)]
pub(super) enum Event {
    Status(Status),
    Placed(Result<ControlGeometry, String>),
    Stop,
    Confirm(bool),
}

fn updates() -> impl iced::futures::Stream<Item = Event> {
    iced::stream::channel(4, async |mut output| {
        let mut status = handsfree::subscribe();
        loop {
            let current = status.borrow_and_update().clone();
            if output.send(Event::Status(current)).await.is_err() || status.changed().await.is_err()
            {
                return;
            }
        }
    })
}

impl Shell {
    pub(super) fn handsfree_subscription(&self) -> Subscription<Message> {
        Subscription::run(updates).map(Message::HandsFree)
    }

    pub(super) fn handsfree_message(&mut self, event: Event) -> Task<Message> {
        self.redraw_only = self.handsfree.window;
        match event {
            Event::Status(status) => {
                let off = status.phase == Phase::Off;
                self.handsfree.status = status;
                if off {
                    self.handsfree
                        .window
                        .take()
                        .map_or_else(Task::none, window::close)
                } else {
                    self.place_handsfree()
                }
            }
            Event::Placed(geometry) => {
                self.handsfree.placing = false;
                if self.handsfree.status.phase == Phase::Off || self.handsfree.window.is_some() {
                    return Task::none();
                }
                match geometry {
                    Ok(geometry) => {
                        let (id, open) =
                            window::open(window_settings(CLASS, geometry.width, geometry.height));
                        self.handsfree.window = Some(id);
                        open.map(Message::Opened)
                    }
                    Err(error) => {
                        eprintln!("enzui-shell hands-free: {error}");
                        Task::none()
                    }
                }
            }
            Event::Stop => {
                handsfree::send(Control::Off);
                Task::none()
            }
            Event::Confirm(yes) => {
                handsfree::send(Control::Confirm(yes));
                Task::none()
            }
        }
    }

    fn place_handsfree(&mut self) -> Task<Message> {
        if self.handsfree.window.is_some() || self.handsfree.placing || !self.bar_ready {
            return Task::none();
        }
        self.handsfree.placing = true;
        let (metrics, bar, compositor) = (self.metrics, self.bar, self.compositor.clone());
        let scale = metrics.text_scale().max(1.0);
        Task::perform(
            async move {
                compositor
                    .prepare_overlay(CLASS, 600.0 * scale, 84.0 * scale, false, metrics, bar)
                    .await
            },
            |result| Message::HandsFree(Event::Placed(result)),
        )
    }

    pub(super) fn handsfree_closed(&mut self, id: window::Id) -> Task<Message> {
        if self.handsfree.window == Some(id) {
            self.handsfree.window = None;
            if self.handsfree.status.phase != Phase::Off {
                return self.place_handsfree();
            }
        }
        Task::none()
    }

    pub(super) fn handsfree_view(&self, id: window::Id) -> Option<Element<'_, Message>> {
        if self.handsfree.window != Some(id) {
            return None;
        }
        let palette = self.tokens().palette;
        let status = &self.handsfree.status;
        let (icon, tint) = match status.phase {
            Phase::Done => ("check", palette.tone_success_fg),
            Phase::Held => ("circle-alert", palette.tone_error_fg),
            Phase::Confirm => ("circle-alert", palette.accent),
            _ => ("mic", palette.accent),
        };
        let title = if status.text.is_empty() {
            "Hands-free".to_owned()
        } else {
            status.text.clone()
        };
        let mut words = column![enz_text(title).size(TextSize::Headline).into_element()].spacing(2);
        if !status.detail.is_empty() {
            words = words.push(
                enz_text(status.detail.clone())
                    .size(TextSize::Footnote)
                    .into_element(),
            );
        }
        let announcement = if status.phase == Phase::Held {
            Announcement::Alert
        } else {
            Announcement::Status
        };
        let spoken = format!("{} {}", status.text, status.detail);
        let words: Element<'_, Message> = SemanticsContainer::leaf(
            container(words).width(Length::Fill),
            announcement.region(&spoken),
        )
        .id("handsfree-status".into())
        .into();
        let mut actions = row![].spacing(8).align_y(Alignment::Center);
        if status.phase == Phase::Confirm {
            actions = actions
                .push(
                    enz_button("No", Message::HandsFree(Event::Confirm(false)))
                        .kind(ButtonKind::Secondary)
                        .id("handsfree-no".into())
                        .into_element(),
                )
                .push(
                    enz_button("Yes", Message::HandsFree(Event::Confirm(true)))
                        .id("handsfree-yes".into())
                        .into_element(),
                );
        }
        actions = actions.push(
            enz_button("Stop", Message::HandsFree(Event::Stop))
                .kind(ButtonKind::Secondary)
                .id("handsfree-stop".into())
                .into_element(),
        );
        let content = row![
            enz_icon(icon).size(22.0).tint(tint).into_element(),
            words,
            actions,
        ]
        .spacing(14)
        .align_y(Alignment::Center);
        let background = palette.surface;
        Some(
            container(content)
                .padding([12, 18])
                .center_y(Length::Fill)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(background.into()),
                    ..Default::default()
                })
                .into(),
        )
    }
}
