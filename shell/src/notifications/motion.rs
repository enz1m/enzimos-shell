//! The timing toasts enter and leave with.
use enzui_theme::{ExpressiveMotion, MotionChannel};
use std::time::Duration;

/// How long each part of a toast's life lasts, and the curve it slides in on.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    pub push: Duration,
    pub slide: Duration,
    pub leave: Duration,
    pub delay: Duration,
    pub fade_in: Duration,
    pub fade_out: Duration,
    pub step: Duration,
    pub mapping: Duration,
    pub update: Duration,
    pub reduced: bool,
    pub curve: Option<ExpressiveMotion>,
}
impl Timing {
    pub fn new(rate: u16, reduced: bool) -> Self {
        let scale = if reduced {
            0.0
        } else {
            crate::motion::duration_factor(rate)
        };
        let ms = |value: u64| Duration::from_secs_f64(value as f64 * f64::from(scale) / 1000.0);
        Self {
            push: ms(180),
            slide: ms(320),
            leave: ms(260),
            delay: ms(500),
            fade_in: ms(220),
            fade_out: ms(90),
            step: ms(150),
            mapping: ms(140),
            update: ms(40),
            reduced,
            curve: None,
        }
    }
    // Bloom keeps the panels' shortened duration; the row push and exit keep
    // their bounded curves.
    #[must_use]
    pub fn with_style(mut self, style: u8, rate: u16) -> Self {
        self.curve = crate::motion::expressive(style).filter(|_| !self.reduced);
        if let Some(curve) = self.curve {
            let base = if curve == ExpressiveMotion::SlowSpatial {
                350.0
            } else {
                curve.base_ms()
            };
            self.slide = Duration::from_micros(
                (base * crate::motion::duration_factor(rate) * 1000.0).round() as u64,
            );
        }
        self
    }
    pub fn overshoot(self) -> f32 {
        self.curve
            .map_or(0.0, |curve| (curve.curve().peak() - 1.0).max(0.0))
    }
    pub fn progress(elapsed: Duration, span: Duration) -> f32 {
        if span.is_zero() {
            1.0
        } else {
            (elapsed.as_secs_f32() / span.as_secs_f32()).clamp(0.0, 1.0)
        }
    }
    pub fn entrance(self, elapsed: Duration, push: bool) -> (f32, f32) {
        let ease = |elapsed, span| 1.0 - (1.0 - Self::progress(elapsed, span)).powi(3);
        (
            if push { ease(elapsed, self.push) } else { 1.0 },
            self.curve.map_or_else(
                || {
                    ease(
                        elapsed.saturating_sub(if push { self.push } else { Duration::ZERO }),
                        self.slide,
                    )
                },
                |curve| {
                    curve.sample(
                        Self::progress(
                            elapsed.saturating_sub(if push { self.push } else { Duration::ZERO }),
                            self.slide,
                        ),
                        MotionChannel::Spatial,
                    )
                },
            ),
        )
    }
    /// How far a leaving toast has gone, `0..=1`.
    pub fn exit(self, elapsed: Duration) -> f32 {
        1.0 - (1.0 - Self::progress(elapsed, self.leave)).powi(3)
    }
}
