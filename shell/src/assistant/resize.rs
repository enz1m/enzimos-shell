use enzimos_shell::{
    compositor::Spot,
    settings::{Change, MAX_ASSISTANT_WIDTH, MIN_ASSISTANT_WIDTH},
};
use iced::{Subscription, Task, mouse, window};

use super::{Message as Assistant, message};
use crate::{Message as ShellMessage, Shell};

const WIDTH_STEP: i16 = 40;
/// The quick question card's width.
const QUICK_WIDTH: f32 = 336.0;

#[derive(Debug, Clone)]
pub(crate) enum Message {
    Start,
    Moved(window::Id, f32),
    Released(window::Id),
    Step(bool),
}

pub(super) struct Drag {
    width: u16,
    /// Set from the first pointer motion so the drag uses the window's own coordinates.
    start: Option<f32>,
    current: f32,
}

impl Drag {
    fn width(&self, right: bool) -> u16 {
        let Some(start) = self.start else {
            return self.width;
        };
        let delta = self.current - start;
        let delta = if right { -delta } else { delta };
        (f32::from(self.width) + delta).round().clamp(
            f32::from(MIN_ASSISTANT_WIDTH),
            f32::from(MAX_ASSISTANT_WIDTH),
        ) as u16
    }
}

pub(super) fn subscription() -> Subscription<ShellMessage> {
    iced::event::listen_with_interest(iced::event::Interest::POINTER, |event, _, id| {
        let event = match event {
            iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
                Message::Moved(id, position.x)
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                Message::Released(id)
            }
            _ => return None,
        };
        Some(message(Assistant::Resize(event)))
    })
}

impl Shell {
    /// The side the panel keeps to; a full-height panel can stand opposite
    /// its corner.
    pub(super) fn assistant_on_right(&self) -> bool {
        self.assistant.panel.as_ref().map_or_else(
            || self.desired_settings.assistant_corner.right(),
            |pane| pane.layout.side == iced::alignment::Horizontal::Right,
        )
    }

    /// The body's width with the room its joins need.
    pub(super) fn assistant_body_width(&self) -> f32 {
        let right = self.assistant_on_right();
        let width = self
            .assistant
            .drag
            .as_ref()
            .map_or(self.desired_settings.assistant_width, |drag| {
                drag.width(right)
            });
        self.assistant.panel.as_ref().map_or_else(
            || f32::from(width),
            |pane| {
                let (left, right) = pane
                    .layout
                    .attachment
                    .insets(f32::from(self.metrics.radius));
                let width = match pane.spot {
                    Spot::Bar => pane.layout.body.width,
                    Spot::Corner { .. } if self.assistant.quick => QUICK_WIDTH + left + right,
                    Spot::Corner { .. } => f32::from(width) + left + right,
                };
                width.min(pane.layout.body.width)
            },
        )
    }

    pub(super) fn assistant_resize(&mut self, event: Message) -> Task<ShellMessage> {
        let on_right = self.assistant_on_right();
        let Some(pane) = self.assistant.panel.as_ref().filter(|pane| pane.visible) else {
            self.assistant.drag = None;
            return Task::none();
        };
        let width = self.assistant_body_width();
        let preferred = self.desired_settings.assistant_width;
        let (left, right) = pane
            .layout
            .attachment
            .insets(f32::from(self.metrics.radius));
        let current = (width - left - right).round() as u16;
        let limit = ((pane.layout.body.width - left - right) as u16)
            .clamp(MIN_ASSISTANT_WIDTH, MAX_ASSISTANT_WIDTH);
        let next = match event {
            Message::Start => {
                self.assistant.drag = Some(Drag {
                    width: current,
                    start: None,
                    current: 0.0,
                });
                return Task::none();
            }
            Message::Moved(window, x) if window == pane.window => {
                if let Some(drag) = self.assistant.drag.as_mut() {
                    drag.start.get_or_insert(x);
                    drag.current = x;
                }
                return Task::none();
            }
            Message::Released(window) if window == pane.window => {
                let Some(drag) = self.assistant.drag.take() else {
                    return Task::none();
                };
                if drag
                    .start
                    .is_none_or(|start| (drag.current - start).abs() < 2.0)
                {
                    return Task::none();
                }
                drag.width(on_right).min(limit)
            }
            Message::Step(wide) if self.assistant.drag.is_none() => current
                .saturating_add_signed(if wide { WIDTH_STEP } else { -WIDTH_STEP })
                .clamp(MIN_ASSISTANT_WIDTH, limit),
            _ => return Task::none(),
        };
        if next == preferred {
            return Task::none();
        }
        self.desired_settings.assistant_width = next;
        self.save_setting(Change::AssistantWidth(next))
    }
}
