//! Background work in the panel under the clock, a row for each job.
//!
//! Step work shows its finished stages as blocks and the stage in progress as
//! a softer, breathing block.

use super::{ActivityMessage, Message, SETTINGS, Shell, percent};
use enzimos_shell::activity::{self, Job, Request};
use enzimos_shell::activity_panel::{self, Action, Figure, Meter, Phase, Row};
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzui_core::semantics::{Role, Semantics};
use enzui_theme::WeightRung;
use enzui_widgets::button::{ButtonKind, ButtonSize, enz_button};
use enzui_widgets::icon::enz_icon;
use enzui_widgets::semantics_container::SemanticsContainer;
use enzui_widgets::text::{enz_text, line_box_px};
use iced::widget::canvas::{self, Canvas, Frame, Path, Program};
use iced::widget::{column, container, row, space};
use iced::{Alignment, Color, Element, Length, Point, Rectangle, Size, mouse, window};
use std::time::Instant;

/// Fill easing time constant: about 110 ms to settle most of the way.
const EASE_S: f32 = 0.11;
/// One indeterminate sweep.
const SWEEP_S: f32 = 1.6;
/// One breath of the step in progress.
const BREATHE_S: f32 = 1.8;
/// The panel's width.
pub(super) const PANEL_WIDTH: f32 = 380.0;

pub(super) struct Look {
    pub(super) text: f32,
    pub(super) icon: f32,
    pub(super) fg: Color,
    pub(super) muted: Color,
    pub(super) accent: Color,
    pub(super) ok: Color,
    pub(super) err: Color,
    pub(super) track: Color,
    pub(super) group: Color,
    pub(super) divider: Color,
    pub(super) reduced: bool,
}

fn alpha(color: Color, a: f32) -> Color {
    Color {
        a: color.a * a,
        ..color
    }
}

impl Shell {
    pub(super) fn activity_look(&self) -> Look {
        let tokens = self.tokens();
        let p = tokens.palette;
        let c = p.surface;
        let light = 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b > 0.5;
        Look {
            text: f32::from(self.metrics.text),
            icon: f32::from(self.metrics.icon),
            fg: p.text,
            muted: p.text_muted,
            accent: p.accent,
            ok: p.tone_success_fg,
            err: p.tone_error_fg,
            track: alpha(p.text, if light { 0.12 } else { 0.16 }),
            group: alpha(p.text, if light { 0.035 } else { 0.05 }),
            divider: alpha(p.text, if light { 0.09 } else { 0.10 }),
            reduced: tokens.motion.reduced_motion,
        }
    }

    pub(super) fn panel_metrics(&self) -> activity_panel::Metrics {
        let text = f32::from(self.metrics.text);
        activity_panel::Metrics {
            body: line_box_px(text),
            small: line_box_px(text - 1.0),
            button: ButtonSize::Sm.tokens().height,
            inset: enzimos_shell::panel_style::INSET,
            gap: enzimos_shell::panel_style::GAP,
        }
    }

    pub(super) fn activity_row<'a>(
        &'a self,
        row: &Row<'a>,
        lk: &Look,
        received: Option<Instant>,
    ) -> Element<'a, Message> {
        let job = row.job;
        let small = lk.text - 1.0;
        let label = job.work.label.clone();
        let words = match row.phase {
            Phase::Running => activity_panel::figure(job).map(long_figure),
            Phase::Failed => {
                (!activity_panel::names_failure(job)).then(|| tr("shell-failed").to_owned())
            }
            Phase::Done => Some(tr("shell-done").to_owned()),
        };
        let words_tint = match row.phase {
            Phase::Running => lk.muted,
            Phase::Failed => lk.err,
            Phase::Done => lk.ok,
        };
        let mut title = row![
            enz_text(label.clone())
                .size_px(lk.text)
                .weight_rung(WeightRung::Semibold)
                .color(lk.fg)
                .single_line_elided()
                .width(Length::Fill)
                .into_element()
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if let Some(words) = &words {
            title = title.push(
                enz_text(words.clone())
                    .size_px(lk.text)
                    .weight_rung(WeightRung::Medium)
                    .tabular_figures(true)
                    .color(words_tint)
                    .into_element(),
            );
        }
        let mut lines = column![title]
            .spacing(activity_panel::LINE_GAP)
            .width(Length::Fill);
        let detail = if row.phase == Phase::Failed {
            activity_panel::failure_reason(job)
        } else {
            job.work.detail.clone()
        };
        if !detail.is_empty() {
            let text = enz_text(detail.clone())
                .size_px(small)
                .color(lk.muted)
                .width(Length::Fill);
            lines = lines.push(if row.phase == Phase::Failed {
                text.wrap(true)
                    .lines(activity_panel::reason_lines(&detail))
                    .into_element()
            } else {
                text.single_line_elided().into_element()
            });
        }
        let eta = received.and_then(|received| activity::status(job, received, Instant::now()));
        match row.phase {
            Phase::Running => {
                let style = MeterStyle {
                    fill: lk.accent,
                    track: lk.track,
                    thickness: activity_panel::METER_HEIGHT,
                    gap: 0.0,
                    step_gap: 3.0,
                };
                lines = lines
                    .push(space().height(activity_panel::METER_GAP))
                    .push(meter(
                        vec![activity_panel::meter(job)],
                        style,
                        lk.reduced,
                        Length::Fill,
                        activity_panel::METER_HEIGHT,
                    ));
                let mut foot = row![
                    container(
                        enz_text(eta.clone().unwrap_or_default())
                            .size_px(small)
                            .tabular_figures(true)
                            .color(lk.muted)
                            .into_element()
                    )
                    .width(Length::Fill)
                ]
                .height(ButtonSize::Sm.tokens().height)
                .align_y(Alignment::Center);
                match row.cancel {
                    Action::Offered => {
                        foot = foot.push(
                            enz_button(
                                tr("shell-cancel"),
                                Message::Activity(ActivityMessage::Ask(
                                    Request::Cancel,
                                    job.id.clone(),
                                )),
                            )
                            .kind(ButtonKind::Secondary)
                            .size(ButtonSize::Sm)
                            .aria_label(tr!("shell-cancel-task", "arg0" => label.clone()))
                            .into_element(),
                        );
                    }
                    Action::Pending => {
                        foot = foot.push(
                            enz_button(
                                tr("shell-cancelling"),
                                Message::Activity(ActivityMessage::Tick),
                            )
                            .kind(ButtonKind::Secondary)
                            .size(ButtonSize::Sm)
                            .enabled(false)
                            .into_element(),
                        );
                    }
                    Action::Unavailable => {}
                }
                if activity_panel::has_foot(row) {
                    lines = lines
                        .push(space().height(activity_panel::FOOT_GAP))
                        .push(foot);
                }
            }
            Phase::Failed => {
                let mut actions = row![].spacing(8).align_y(Alignment::Center);
                match row.retry {
                    Action::Offered => {
                        actions = actions.push(
                            enz_button(
                                tr("shell-try-again"),
                                Message::Activity(ActivityMessage::Ask(
                                    Request::Retry,
                                    job.id.clone(),
                                )),
                            )
                            .kind(ButtonKind::Accent)
                            .size(ButtonSize::Sm)
                            .aria_label(tr!("shell-try-task-again", "arg0" => label.clone()))
                            .into_element(),
                        );
                    }
                    Action::Pending => {
                        actions = actions.push(
                            enz_button(
                                tr("shell-retrying"),
                                Message::Activity(ActivityMessage::Tick),
                            )
                            .kind(ButtonKind::Accent)
                            .size(ButtonSize::Sm)
                            .enabled(false)
                            .into_element(),
                        );
                    }
                    Action::Unavailable => {}
                }
                // The failure leaves once the panel was open.
                let app = enzimos_shell::search::catalogue::app_identity(&job.app_id).0;
                let leave = match app {
                    _ if job.app_id == SETTINGS => enz_button(
                        tr("shell-open-settings"),
                        Message::Activity(ActivityMessage::Open(
                            job.app_id.clone(),
                            job.work.symbol.clone(),
                        )),
                    )
                    .kind(ButtonKind::Secondary),
                    Some(app) => enz_button(
                        tr!("shell-open-3", "arg0" => app),
                        Message::Activity(ActivityMessage::Open(job.app_id.clone(), None)),
                    )
                    .kind(ButtonKind::Secondary),
                    None => enz_button(
                        tr("shell-dismiss"),
                        Message::Activity(ActivityMessage::Dismiss(job.id.clone())),
                    )
                    .kind(ButtonKind::Ghost)
                    .aria_label(tr!("shell-dismiss-task", "arg0" => label.clone())),
                };
                actions = actions.push(leave.size(ButtonSize::Sm).into_element());
                lines = lines
                    .push(space().height(activity_panel::METER_GAP))
                    .push(container(actions).height(ButtonSize::Sm.tokens().height));
            }
            Phase::Done => {}
        }
        let tint = match row.phase {
            Phase::Running => lk.muted,
            Phase::Failed => lk.err,
            Phase::Done => lk.ok,
        };
        let glyph: Element<'_, Message> = match row.phase {
            Phase::Running => symbol(job, 18.0, tint),
            Phase::Failed => enz_icon("circle-alert")
                .size(18.0)
                .tint(tint)
                .into_element(),
            Phase::Done => enz_icon("circle-check")
                .size(18.0)
                .tint(tint)
                .into_element(),
        };
        let body_line = line_box_px(lk.text);
        let content = container(
            row![
                container(glyph)
                    .width(20)
                    .height(body_line)
                    .center_y(body_line),
                lines,
            ]
            .spacing(12)
            .width(Length::Fill),
        )
        .padding([activity_panel::ROW_PADDING, 12.0]);
        // Screen readers hear the row as one item: what, how far, how long.
        let summary = [
            Some(label),
            words,
            (!detail.is_empty()).then_some(detail),
            eta,
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
        SemanticsContainer::new(content, Semantics::new(Role::Group).label(summary)).into()
    }
}

pub(super) fn divider<'a>(color: Color) -> Element<'a, Message> {
    container(
        container(space().height(1))
            .width(Length::Fill)
            .height(1)
            .style(move |_| container::Style {
                background: Some(color.into()),
                ..Default::default()
            }),
    )
    .padding(iced::Padding {
        left: 44.0,
        ..Default::default()
    })
    .into()
}

pub(super) fn figure_text<'a>(
    text: impl Into<String>,
    px: f32,
    color: Color,
) -> Element<'a, Message> {
    enz_text(text.into())
        .size_px(px)
        .weight_rung(WeightRung::Medium)
        .tabular_figures(true)
        .color(color)
        .into_element()
}

/// The publisher's symbolic icon when the icon set knows it, else a generic glyph.
pub(super) fn symbol<'a>(job: &Job, size: f32, tint: Color) -> Element<'a, Message> {
    let name = job
        .work
        .symbol
        .as_deref()
        .and_then(enzui_icons::canonical_icon_name)
        .unwrap_or("activity");
    enz_icon(name).size(size).tint(tint).into_element()
}

fn long_figure(figure: Figure) -> String {
    match figure {
        Figure::Percent(value) => percent(f32::from(value) / 100.0),
        Figure::Step { current, total } => {
            tr!("shell-activity-step", "arg0" => current.to_string(), "arg1" => total.to_string())
        }
    }
}

// ---------------------------------------------------------------------------
// Meter: one canvas for every progress shape, easing in its own state
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct MeterStyle {
    fill: Color,
    track: Color,
    thickness: f32,
    gap: f32,
    step_gap: f32,
}

struct MeterView {
    tracks: Vec<Meter>,
    style: MeterStyle,
    reduced: bool,
}

#[derive(Default)]
struct MeterState {
    shown: Vec<f32>,
    blocks: Vec<Vec<f32>>,
    last: Option<Instant>,
    epoch: Option<Instant>,
}

fn target(track: Meter) -> f32 {
    match track {
        Meter::Fraction(fraction) => fraction,
        Meter::Steps { done, total } => done as f32 / total as f32,
        Meter::Indeterminate => 0.0,
    }
}

/// Finished blocks are solid, the block in progress half strength, the rest track.
fn block_target(done: u64, block: u64) -> f32 {
    if block < done {
        1.0
    } else if block == done {
        0.5
    } else {
        0.0
    }
}

impl MeterView {
    fn animates(&self) -> bool {
        !self.reduced
            && self
                .tracks
                .iter()
                .any(|track| matches!(track, Meter::Indeterminate | Meter::Steps { .. }))
    }
}

impl Program<Message> for MeterView {
    type State = MeterState;

    fn frame_interest(&self, state: &MeterState) -> bool {
        self.animates()
            || state.shown.len() != self.tracks.len()
            || self
                .tracks
                .iter()
                .zip(&state.shown)
                .any(|(track, shown)| (target(*track) - shown).abs() > 0.001)
    }

    fn update(
        &self,
        state: &mut MeterState,
        event: &iced::Event,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let iced::Event::Window(window::Event::RedrawRequested(now)) = event else {
            return None;
        };
        let now = *now;
        state.epoch.get_or_insert(now);
        let fresh = state.shown.len() != self.tracks.len();
        if fresh {
            state.shown = self.tracks.iter().map(|track| target(*track)).collect();
            state.blocks = vec![Vec::new(); self.tracks.len()];
        }
        let dt = state
            .last
            .map_or(0.0, |last| {
                now.saturating_duration_since(last).as_secs_f32()
            })
            .min(0.1);
        state.last = Some(now);
        // Reduced motion jumps straight to each new value.
        let k = if self.reduced {
            1.0
        } else {
            1.0 - (-dt / EASE_S).exp()
        };
        let mut moving = false;
        for (index, track) in self.tracks.iter().enumerate() {
            let goal = target(*track);
            let shown = &mut state.shown[index];
            *shown += (goal - *shown) * k;
            if (goal - *shown).abs() > 0.001 {
                moving = true;
            } else {
                *shown = goal;
            }
            if let Meter::Steps { done, total } = *track {
                let blocks = &mut state.blocks[index];
                if blocks.len() != total as usize {
                    *blocks = (0..total).map(|block| block_target(done, block)).collect();
                }
                for (block, value) in blocks.iter_mut().enumerate() {
                    let goal = block_target(done, block as u64);
                    *value += (goal - *value) * k;
                    if (goal - *value).abs() > 0.002 {
                        moving = true;
                    } else {
                        *value = goal;
                    }
                }
            }
        }
        (moving || self.animates()).then(canvas::Action::request_redraw)
    }

    fn draw(
        &self,
        state: &MeterState,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let st = self.style;
        let h = st.thickness;
        let count = self.tracks.len().max(1) as f32;
        let total_h = count * h + (count - 1.0) * st.gap;
        let y0 = ((bounds.height - total_h) / 2.0).round();
        let w = bounds.width;
        let elapsed = state.epoch.zip(state.last).map_or(0.0, |(epoch, last)| {
            last.saturating_duration_since(epoch).as_secs_f32()
        });
        let pill = |frame: &mut Frame, x: f32, y: f32, width: f32, color: Color| {
            if width <= 0.2 || color.a <= 0.001 {
                return;
            }
            frame.fill(
                &Path::rounded_rectangle(
                    Point::new(x, y),
                    Size::new(width.max(h.min(width)), h),
                    iced::border::Radius::from((h / 2.0).min(width / 2.0)),
                ),
                color,
            );
        };
        let block = |frame: &mut Frame, x: f32, y: f32, width: f32, color: Color| {
            if color.a <= 0.001 {
                return;
            }
            frame.fill(
                &Path::rounded_rectangle(
                    Point::new(x, y),
                    Size::new(width, h),
                    iced::border::Radius::from((h / 2.0).min(1.5)),
                ),
                color,
            );
        };
        for (index, track) in self.tracks.iter().enumerate() {
            let y = y0 + index as f32 * (h + st.gap);
            match *track {
                Meter::Fraction(goal) => {
                    pill(&mut frame, 0.0, y, w, st.track);
                    let shown = state.shown.get(index).copied().unwrap_or(goal);
                    if shown > 0.0 {
                        pill(&mut frame, 0.0, y, (w * shown).max(h), st.fill);
                    }
                }
                Meter::Steps { done, total } => {
                    let blocks = total as usize;
                    let seg = ((w - st.step_gap * (blocks - 1) as f32) / blocks as f32).max(1.0);
                    for b in 0..blocks {
                        let x = b as f32 * (seg + st.step_gap);
                        block(&mut frame, x, y, seg, st.track);
                        let mut strength = state
                            .blocks
                            .get(index)
                            .and_then(|values| values.get(b))
                            .copied()
                            .unwrap_or_else(|| block_target(done, b as u64));
                        if b as u64 == done && !self.reduced {
                            let phase = (elapsed / BREATHE_S * std::f32::consts::TAU).sin();
                            strength = 0.6 + 0.1 * phase;
                        }
                        block(&mut frame, x, y, seg, alpha(st.fill, strength));
                    }
                }
                Meter::Indeterminate => {
                    pill(&mut frame, 0.0, y, w, st.track);
                    if self.reduced {
                        // Still: an even dashed run says "working" without an amount.
                        let dashes = 5.0;
                        let dash = (w / (dashes * 2.0 - 1.0)).max(h);
                        for d in 0..5 {
                            pill(
                                &mut frame,
                                d as f32 * dash * 2.0,
                                y,
                                dash,
                                alpha(st.fill, 0.55),
                            );
                        }
                    } else {
                        let seg = (w * 0.32).max(h * 3.0);
                        let p = (elapsed % SWEEP_S) / SWEEP_S;
                        let eased = 0.5 - 0.5 * (p * std::f32::consts::PI).cos();
                        let x = -seg + eased * (w + seg);
                        let (x0, x1) = (x.max(0.0), (x + seg).min(w));
                        pill(&mut frame, x0, y, x1 - x0, st.fill);
                    }
                }
            }
        }
        vec![frame.into_geometry()]
    }
}

fn meter<'a>(
    tracks: Vec<Meter>,
    style: MeterStyle,
    reduced: bool,
    width: impl Into<Length>,
    height: f32,
) -> Element<'a, Message> {
    Canvas::new(MeterView {
        tracks,
        style,
        reduced,
    })
    .width(width)
    .height(height)
    .into()
}
