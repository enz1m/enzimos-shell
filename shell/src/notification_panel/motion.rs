pub(super) use enzimos_shell::notifications::motion::Timing;

impl crate::Shell {
    pub(super) fn toast_timing(&self) -> Timing {
        let rate = self.desired_settings.compositor.animation_rate;
        Timing::new(rate, self.tokens().motion.reduced_motion)
            .with_style(self.desired_settings.compositor.animation_style, rate)
    }
    pub(super) fn toast_overshoot(&self) -> f32 {
        let travel = self.notification_width()
            + 2.0 * enzimos_shell::notifications::card::SHADOW_MARGIN;
        (travel * self.toast_timing().overshoot())
            .ceil()
            .min(enzimos_shell::compositor::MAX_TOAST_OVERSHOOT)
    }
}
