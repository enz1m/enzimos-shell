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
    spinner::enz_spinner,
    text::{TextSize, enz_text},
};
use std::time::{Duration, Instant};
use iced::futures::SinkExt as _;
use iced::widget::{column, container, row};
use iced::{Alignment, Element, Length, Subscription, Task, window};

const CLASS: &str = "dev.enzui.HandsFree";

/// How long a correction stays visible in place of the request.
const STEER: Duration = Duration::from_secs(4);

#[derive(Default)]
pub(super) struct HandsFree {
    status: Status,
    window: Option<window::Id>,
    placing: bool,
    steer: Option<(String, Instant)>,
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
    SteerExpired,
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
                let steered = !status.steer.is_empty();
                if steered {
                    self.handsfree.steer = Some((status.steer.clone(), Instant::now()));
                }
                self.handsfree.status = status;
                if steered {
                    return Task::batch([
                        self.place_handsfree(),
                        Task::perform(tokio::time::sleep(STEER), |()| Message::HandsFree(Event::SteerExpired)),
                    ]);
                }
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
            Event::SteerExpired => {
                if self.handsfree.steer.as_ref().is_some_and(|(_, at)| at.elapsed() >= STEER) {
                    self.handsfree.steer = None;
                }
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
                    .prepare_overlay(CLASS, 560.0 * scale, 96.0 * scale, false, metrics, bar)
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
        let tokens = self.tokens();
        let palette = tokens.palette;
        let reduced = tokens.motion.reduced_motion;
        let status = &self.handsfree.status;
        let steer = self
            .handsfree
            .steer
            .as_ref()
            .filter(|(_, at)| at.elapsed() < STEER)
            .map(|(text, _)| text.clone());
        let request = if status.request.is_empty() {
            String::new()
        } else {
            format!("“{}”", head(&status.request, 60))
        };
        // Rows: A context, B the main line, C progress or what to do next.
        let (a, b, c) = match status.phase {
            Phase::Starting => (String::new(), or(&status.text, "Starting hands-free…"), status.detail.clone()),
            Phase::Listening if !status.partial.is_empty() => {
                (request, tail(&status.partial, 48), "Listening".to_owned())
            }
            Phase::Listening => (request, or(&status.text, "Say what to do"), or(&status.detail, "Listening")),
            Phase::Heard => (String::new(), head(&status.text, 48), or(&status.detail, "Planning…")),
            Phase::Working => {
                let mut progress = if status.step == 0 {
                    String::new()
                } else if status.steps_total > status.step {
                    format!("Step {} of ~{}", status.step, status.steps_total)
                } else {
                    format!("Step {}", status.step)
                };
                if !status.plan_next.is_empty() {
                    if !progress.is_empty() {
                        progress.push_str(" · ");
                    }
                    progress.push_str("Next: ");
                    progress.push_str(&status.plan_next.join(", "));
                }
                (request, head(&status.text, 40), head(&progress, 70))
            }
            Phase::Confirm => (request, head(&status.text, 48), head(&status.detail, 70)),
            Phase::Done => (
                request,
                head(&status.text, 48),
                or(&status.detail, "Say another task, or “stop listening”"),
            ),
            Phase::Held | Phase::Off => (request, head(&status.text, 48), head(&status.detail, 70)),
        };
        let row_a: Element<'_, Message> = match steer.filter(|_| status.phase == Phase::Working) {
            Some(steer) => {
                let (soft, accent) = (palette.accent_soft, palette.accent);
                container(
                    enz_text(format!("↻ Correction: “{}”", head(&steer, 48)))
                        .size(TextSize::Caption)
                        .color(accent)
                        .into_element(),
                )
                .padding([1, 8])
                .style(move |_| container::Style {
                    background: Some(soft.into()),
                    border: iced::Border { radius: 8.0.into(), ..Default::default() },
                    ..Default::default()
                })
                .into()
            }
            None => enz_text(a)
                .size(TextSize::Caption)
                .color(palette.text_muted)
                .into_element(),
        };
        let words = column![
            row_a,
            enz_text(b.clone()).size(TextSize::Headline).into_element(),
            enz_text(c.clone())
                .size(TextSize::Footnote)
                .color(palette.text_muted)
                .into_element(),
        ]
        .spacing(1);
        let (announcement, spoken) = match status.phase {
            Phase::Confirm => (Announcement::Alert, format!("{b}. {c}")),
            Phase::Held => (Announcement::Alert, format!("{b}. {c}")),
            Phase::Done => (Announcement::Status, format!("{b}. {c}")),
            Phase::Working => (Announcement::Status, format!("Step {}: {b}", status.step)),
            _ => (Announcement::Status, b.clone()),
        };
        let words: Element<'_, Message> = SemanticsContainer::leaf(
            container(words).width(Length::Fill),
            announcement.region(&spoken),
        )
        .id("handsfree-status".into())
        .into();
        let icon: Element<'_, Message> = match status.phase {
            Phase::Working => enz_spinner().size(20.0).reduced_motion(reduced).into_element(),
            Phase::Done => enz_icon("check").size(20.0).tint(palette.tone_success_fg).into_element(),
            Phase::Held => enz_icon("circle-alert").size(20.0).tint(palette.tone_error_fg).into_element(),
            Phase::Confirm => enz_icon("circle-alert").size(20.0).tint(palette.tone_warning_fg).into_element(),
            Phase::Starting => enz_icon("mic").size(20.0).tint(palette.text_subtle).into_element(),
            _ => enz_icon("mic").size(20.0).tint(palette.accent).into_element(),
        };
        let mut actions = row![].spacing(8).align_y(Alignment::Center);
        if status.phase == Phase::Confirm {
            let verb = or(&status.confirm_verb, "Yes");
            let destructive = matches!(verb.as_str(), "Send" | "Delete" | "Pay" | "Close" | "Buy" | "Discard" | "Remove");
            actions = actions
                .push(
                    enz_button("No", Message::HandsFree(Event::Confirm(false)))
                        .kind(ButtonKind::Secondary)
                        .id("handsfree-no".into())
                        .into_element(),
                )
                .push(
                    enz_button(verb, Message::HandsFree(Event::Confirm(true)))
                        .kind(if destructive { ButtonKind::Destructive } else { ButtonKind::Primary })
                        .id("handsfree-yes".into())
                        .into_element(),
                );
        }
        let stopped = status.phase == Phase::Held && !status.recoverable;
        actions = actions.push(
            enz_button(if stopped { "Close" } else { "Stop" }, Message::HandsFree(Event::Stop))
                .kind(if stopped { ButtonKind::Quiet } else { ButtonKind::Secondary })
                .id("handsfree-stop".into())
                .into_element(),
        );
        let content = row![container(icon).width(24).center_x(24), words, actions]
            .spacing(14)
            .align_y(Alignment::Center);
        let (background, edge) = (palette.surface_elevated, palette.border);
        Some(
            container(content)
                .padding([14, 18])
                .center_y(Length::Fill)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(background.into()),
                    border: iced::Border { color: edge, width: 1.0, radius: 18.0.into() },
                    ..Default::default()
                })
                .into(),
        )
    }
}

fn or(value: &str, fallback: &str) -> String {
    if value.is_empty() { fallback.to_owned() } else { value.to_owned() }
}

/// The start of a line, with an ellipsis when it is cut.
fn head(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_owned()
    } else {
        format!("{}…", text.chars().take(limit.saturating_sub(1)).collect::<String>())
    }
}

/// The end of a line (live speech), with a leading ellipsis when it is cut.
fn tail(text: &str, limit: usize) -> String {
    let count = text.chars().count();
    if count <= limit {
        text.to_owned()
    } else {
        format!("…{}", text.chars().skip(count - limit + 1).collect::<String>())
    }
}
