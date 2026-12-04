//! A fingerprint drawing whose ridges fill in as an enrollment gathers scans.
//!
//! The drawing animates itself on presented frames: the fill eases toward the
//! requested progress, a rejected scan flashes the empty ridges, and success
//! turns the print green with a check badge. With reduced motion every change
//! lands at once and nothing pulses.

use iced::widget::canvas::{self, Frame, LineCap, Path, Program, Stroke, path::arc::Elliptical};
use iced::{Color, Element, Point, Radians, Rectangle, Renderer, Size, Theme, Vector};
use std::time::{Duration, Instant};

/// What the drawing shows; the state animates toward it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FingerprintArt {
    /// Accepted scans as a fraction of those needed, 0 to 1.
    pub progress: f32,
    /// Increases by one for each rejected scan.
    pub retries: u32,
    /// The enrollment finished.
    pub done: bool,
    /// The reader waits for the first touch; the empty ridges breathe.
    pub waiting: bool,
    pub reduced_motion: bool,
}

#[derive(Default)]
pub struct ArtState {
    shown: f32,
    target: f32,
    fill: Option<(Instant, f32)>,
    now: Option<Instant>,
    retries: u32,
    warned_at: Option<Instant>,
    done_at: Option<Instant>,
}

const VIEW: Size = Size::new(100.0, 100.0);
const CENTER: Point = Point::new(50.0, 60.0);
const RIDGE_WIDTH: f32 = 3.4;
/// Each ridge's arcs in degrees, clockwise from the right, innermost first.
const RIDGES: [&[(f32, f32)]; 8] = [
    &[(160.0, 380.0)],
    &[(140.0, 300.0), (318.0, 400.0)],
    &[(130.0, 250.0), (265.0, 410.0)],
    &[(125.0, 330.0), (345.0, 415.0)],
    &[(135.0, 215.0), (230.0, 405.0)],
    &[(150.0, 290.0), (305.0, 395.0)],
    &[(170.0, 380.0)],
    &[(195.0, 255.0), (270.0, 345.0)],
];
const FILL_EASE: Duration = Duration::from_millis(420);
const WARN: Duration = Duration::from_millis(700);
const SUCCESS: Duration = Duration::from_millis(900);
const BREATH: f32 = 2.4;

fn radii(ridge: usize) -> (f32, f32) {
    (5.0 + 6.0 * ridge as f32, 7.0 + 7.2 * ridge as f32)
}

fn arc_length(ridge: usize, (start, end): (f32, f32)) -> f32 {
    let (rx, ry) = radii(ridge);
    (rx + ry) * 0.5 * (end - start).to_radians()
}

fn fraction(since: Option<Instant>, now: Option<Instant>, span: Duration) -> Option<f32> {
    let elapsed = now?.saturating_duration_since(since?);
    (elapsed < span).then(|| elapsed.as_secs_f32() / span.as_secs_f32())
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color::from_rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

impl FingerprintArt {
    fn moving(&self, state: &ArtState) -> bool {
        if self.reduced_motion {
            return (state.shown - self.target()).abs() > f32::EPSILON;
        }
        (state.shown - self.target()).abs() > f32::EPSILON
            || state.retries != self.retries
            || fraction(state.warned_at, state.now, WARN).is_some()
            || (self.done
                && (state.done_at.is_none()
                    || fraction(state.done_at, state.now, SUCCESS).is_some()))
            || (self.waiting && self.progress <= 0.0)
    }

    fn target(&self) -> f32 {
        if self.done {
            1.0
        } else {
            self.progress.clamp(0.0, 1.0)
        }
    }
}

impl<Message> Program<Message> for FingerprintArt {
    type State = ArtState;

    fn frame_interest(&self, state: &Self::State) -> bool {
        self.moving(state)
    }

    fn update(
        &self,
        state: &mut Self::State,
        event: &iced::Event,
        _bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let iced::Event::Window(iced::window::Event::RedrawRequested(now)) = event else {
            return None;
        };
        let now = *now;
        let target = self.target();
        if self.reduced_motion {
            state.shown = target;
            state.target = target;
            state.fill = None;
            state.retries = self.retries;
            state.done_at = self.done.then_some(now);
            return None;
        }
        state.now = Some(now);
        if (state.target - target).abs() > f32::EPSILON {
            state.target = target;
            state.fill = Some((now, state.shown));
        }
        if let Some((started, from)) = state.fill {
            if let Some(t) = fraction(Some(started), Some(now), FILL_EASE) {
                state.shown = target + (from - target) * (1.0 - t).powi(3);
            } else {
                state.shown = target;
                state.fill = None;
            }
        }
        if state.retries != self.retries {
            state.retries = self.retries;
            state.warned_at = Some(now);
        }
        if self.done && state.done_at.is_none() {
            state.done_at = Some(now);
        } else if !self.done {
            state.done_at = None;
        }
        self.moving(state).then(canvas::Action::request_redraw)
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let palette = enzui_widgets::theme_lookup::palette(theme);
        let mut frame = Frame::new(renderer, bounds.size());
        let scale = (bounds.width / VIEW.width).min(bounds.height / VIEW.height);
        let success = if self.reduced_motion {
            if self.done { 1.0 } else { 0.0 }
        } else if self.done {
            fraction(state.done_at, state.now, SUCCESS).unwrap_or(1.0)
        } else {
            0.0
        };
        // An overshooting ease gives the finished print a small pop.
        let pop = (success * std::f32::consts::PI).sin() * 0.05;
        let size = scale * (1.0 + pop);
        frame.translate(Vector::new(
            (bounds.width - VIEW.width * size) * 0.5,
            (bounds.height - VIEW.height * size) * 0.5,
        ));
        frame.scale(size);

        let warn = fraction(state.warned_at, state.now, WARN)
            .filter(|_| !self.reduced_motion)
            .map_or(0.0, |t| (1.0 - t) * (t * 6.0).min(1.0));
        let breath = match state.now {
            Some(now) if self.waiting && !self.reduced_motion && self.progress <= 0.0 => {
                0.5 - 0.5 * (epoch_seconds(now) / BREATH * std::f32::consts::TAU).cos()
            }
            _ => 0.0,
        };
        let empty = Color {
            a: 0.16 + 0.12 * breath,
            ..palette.text
        };
        let empty = mix(
            empty,
            Color {
                a: 0.85,
                ..palette.warning
            },
            warn,
        );
        let filled = mix(palette.accent, palette.success, success);

        let total: f32 = RIDGES
            .iter()
            .enumerate()
            .flat_map(|(ridge, arcs)| arcs.iter().map(move |arc| arc_length(ridge, *arc)))
            .sum();
        let mut remaining = total * state.shown.clamp(0.0, 1.0);
        let stroke = |color: Color| {
            Stroke::default()
                .with_width(RIDGE_WIDTH)
                .with_line_cap(LineCap::Round)
                .with_color(color)
        };
        for (ridge, arcs) in RIDGES.iter().enumerate() {
            let (rx, ry) = radii(ridge);
            for &(start, end) in *arcs {
                let path = |from: f32, to: f32| {
                    Path::new(|builder| {
                        builder.ellipse(Elliptical {
                            center: CENTER,
                            radii: Vector::new(rx, ry),
                            rotation: Radians(0.0),
                            start_angle: Radians(from.to_radians()),
                            end_angle: Radians(to.to_radians()),
                        });
                    })
                };
                frame.stroke(&path(start, end), stroke(empty));
                let length = arc_length(ridge, (start, end));
                let part = (remaining / length).clamp(0.0, 1.0);
                remaining = (remaining - length).max(0.0);
                if part > 0.0 {
                    frame.stroke(&path(start, start + (end - start) * part), stroke(filled));
                }
            }
        }

        if success > 0.0 {
            let grow = 1.0 - (1.0 - success).powi(3);
            let badge = Point::new(84.0, 84.0);
            frame.fill(
                &Path::circle(badge, 12.0 * grow),
                Color {
                    a: success.min(1.0),
                    ..palette.success
                },
            );
            let tick = Path::new(|builder| {
                builder.move_to(Point::new(badge.x - 5.5 * grow, badge.y + 0.5 * grow));
                builder.line_to(Point::new(badge.x - 1.5 * grow, badge.y + 4.5 * grow));
                builder.line_to(Point::new(badge.x + 6.0 * grow, badge.y - 4.0 * grow));
            });
            frame.stroke(
                &tick,
                Stroke::default()
                    .with_width(3.0)
                    .with_line_cap(LineCap::Round)
                    .with_color(Color::WHITE),
            );
        }
        vec![frame.into_geometry()]
    }
}

fn epoch_seconds(now: Instant) -> f32 {
    thread_local! {
        static ORIGIN: Instant = Instant::now();
    }
    ORIGIN.with(|origin| now.saturating_duration_since(*origin).as_secs_f32())
}

/// The drawing at `height` px, labelled for screen readers.
pub fn fingerprint_art<'a, Message: 'a>(
    art: FingerprintArt,
    height: f32,
    label: impl Into<String>,
) -> Element<'a, Message> {
    enzui_widgets::canvas_view::enz_canvas(art)
        .width(height * VIEW.width / VIEW.height)
        .height(height)
        .label(label)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(art: &FingerprintArt, state: &mut ArtState, at: Instant) -> bool {
        let event = iced::Event::Window(iced::window::Event::RedrawRequested(at));
        Program::<()>::update(
            art,
            state,
            &event,
            Rectangle::default(),
            iced::mouse::Cursor::Unavailable,
        )
        .is_some()
    }

    fn art(progress: f32, reduced_motion: bool) -> FingerprintArt {
        FingerprintArt {
            progress,
            retries: 0,
            done: false,
            waiting: false,
            reduced_motion,
        }
    }

    #[test]
    fn reduced_motion_lands_at_once_and_stops_asking_for_frames() {
        let art = art(0.6, true);
        let mut state = ArtState::default();
        assert!(Program::<()>::frame_interest(&art, &state));
        assert!(!frame(&art, &mut state, Instant::now()));
        assert!((state.shown - 0.6).abs() < f32::EPSILON);
        assert!(!Program::<()>::frame_interest(&art, &state));
    }

    #[test]
    fn the_fill_eases_toward_progress_and_then_idles() {
        let art = art(0.4, false);
        let mut state = ArtState::default();
        let start = Instant::now();
        assert!(frame(&art, &mut state, start));
        assert!(frame(&art, &mut state, start + Duration::from_millis(16)));
        let early = state.shown;
        assert!(early > 0.0 && early < 0.4, "eased, not jumped: {early}");
        let settled = start + Duration::from_secs(2);
        frame(&art, &mut state, settled);
        assert!((state.shown - 0.4).abs() < f32::EPSILON);
        assert!(!Program::<()>::frame_interest(&art, &state));

        let next = FingerprintArt {
            progress: 0.6,
            ..art
        };
        let resumed = settled + Duration::from_secs(8);
        assert!(frame(&next, &mut state, resumed));
        assert!((state.shown - 0.4).abs() < f32::EPSILON);
        assert!(frame(&next, &mut state, resumed + Duration::from_millis(8)));
        assert!(state.shown > 0.4 && state.shown < 0.6);
    }

    #[test]
    fn success_animates_for_a_bounded_time() {
        let done = FingerprintArt {
            done: true,
            ..art(1.0, false)
        };
        let mut state = ArtState {
            shown: 1.0,
            target: 1.0,
            ..ArtState::default()
        };
        let start = Instant::now();
        assert!(frame(&done, &mut state, start));
        assert!(frame(&done, &mut state, start + Duration::from_millis(400)));
        assert!(!frame(
            &done,
            &mut state,
            start + SUCCESS + Duration::from_millis(50)
        ));
    }
}
