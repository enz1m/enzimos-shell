use super::{Message, Shell};
use enzui_shell::googlebook_light_bar::{self, Command, Frame, Mode, Outcome};
use iced::{Subscription, Task};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct State {
    applied: Option<Command>,
    dark_failed: bool,
    dark_retry: bool,
    dark_may_hold: bool,
    last_write: Option<Instant>,
    last_frame_request: Option<Instant>,
    pending: bool,
    may_own_bar: bool,
    retry_at: Option<Instant>,
    last_error: Option<String>,
    peak: Option<(Instant, u64, u8)>,
    phase: u8,
}

impl Shell {
    pub(crate) fn light_bar_subscription(&self) -> Subscription<Message> {
        if !self.light_bar_supported {
            return Subscription::none();
        }
        if self.desired_settings.light_bar.mode == Mode::Off {
            return Subscription::none();
        }
        let audio = self.light_bar_audio_target();
        let wanted = self.light_bar_frame();
        let period = if self.light_bar_charging() || audio.is_some() {
            Duration::from_millis(300)
        } else {
            Duration::from_secs(1)
        };
        let updates = if wanted.is_some() || self.light_bar.may_own_bar {
            iced::time::every(period).map(|_| Message::LightBarTick)
        } else {
            Subscription::none()
        };
        let audio = audio.map_or_else(Subscription::none, |target| {
            Subscription::run_with(target, |serial| monitor(*serial))
        });
        Subscription::batch([updates, audio])
    }

    fn light_bar_charging(&self) -> bool {
        let preferences = self.desired_settings.light_bar;
        preferences.mode != Mode::Off
            && preferences.charging
            && self
                .system
                .battery
                .as_ref()
                .is_some_and(|battery| battery.external_power)
    }

    fn light_bar_audio_target(&self) -> Option<u64> {
        if self.desired_settings.light_bar.mode != Mode::Music || self.light_bar_charging() {
            return None;
        }
        self.privacy.playback_output
    }

    fn light_bar_frame(&self) -> Option<Frame> {
        let battery = self.system.battery.as_ref();
        let peak = self
            .light_bar
            .peak
            .filter(|(at, target, _)| {
                at.elapsed() < Duration::from_millis(600)
                    && Some(*target) == self.light_bar_audio_target()
            })
            .map_or(0, |(_, _, peak)| peak);
        self.desired_settings.light_bar.frame(
            battery.map(|battery| battery.percent),
            battery.is_some_and(|battery| battery.external_power),
            self.notification.unread() != 0,
            peak,
            self.light_bar.phase,
        )
    }

    pub(crate) fn light_bar_sync(&mut self) -> Task<Message> {
        if !self.light_bar_supported {
            return Task::none();
        }
        if self.desired_settings.light_bar.mode == Mode::Off {
            return self.update_light_bar();
        }
        self.light_bar.dark_failed = false;
        self.light_bar.dark_retry = false;
        Task::none()
    }

    pub(crate) fn light_bar_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::LightBarPeak(target, peak) => {
                self.light_bar.peak = Some((Instant::now(), target, peak));
                Task::none()
            }
            Message::LightBarRetry => self.light_bar_sync(),
            Message::LightBarTick => self.update_light_bar(),
            Message::LightBarDone(command, result) => {
                let state = &mut self.light_bar;
                state.pending = false;
                match result {
                    Ok(Outcome::Applied) => {
                        state.applied = Some(command);
                        state.dark_may_hold = command == Command::Dark;
                        state.may_own_bar = command != Command::Restore;
                        state.last_write = Some(Instant::now());
                        state.last_error = None;
                        state.retry_at = None;
                    }
                    Ok(Outcome::Paused) => {
                        state.applied = None;
                        state.retry_at = Some(Instant::now() + Duration::from_secs(1));
                    }
                    Ok(Outcome::Busy) => {
                        state.retry_at = Some(Instant::now() + Duration::from_millis(250));
                        if command == Command::Dark {
                            if !state.dark_retry {
                                state.dark_retry = true;
                                return Task::perform(
                                    async { tokio::time::sleep(Duration::from_millis(300)).await },
                                    |()| Message::LightBarRetry,
                                );
                            }
                            state.dark_failed = true;
                        }
                    }
                    Err(error) => {
                        if state.last_error.as_ref() != Some(&error) {
                            eprintln!("enzui-shell: lid light bar: {error}");
                            state.last_error = Some(error);
                        }
                        state.retry_at = Some(Instant::now() + Duration::from_secs(3));
                        state.dark_failed |= command == Command::Dark;
                    }
                }
                self.light_bar_sync()
            }
            _ => Task::none(),
        }
    }

    fn update_light_bar(&mut self) -> Task<Message> {
        let charging = self.light_bar_charging();
        let mode = self.desired_settings.light_bar.mode;
        let state = &mut self.light_bar;
        if state.pending || state.retry_at.is_some_and(|at| Instant::now() < at) {
            return Task::none();
        }
        if charging
            && state
                .last_write
                .is_none_or(|at| at.elapsed() >= Duration::from_millis(180))
        {
            state.phase = (state.phase + 1) % 4;
        }
        let command = if mode == Mode::Off {
            Command::Dark
        } else {
            self.light_bar_frame()
                .map_or(Command::Restore, Command::Frame)
        };
        let state = &mut self.light_bar;
        if command == Command::Restore
            && !state.dark_may_hold
            && state
                .last_frame_request
                .is_some_and(|at| at.elapsed() >= Duration::from_secs(15))
        {
            state.may_own_bar = false;
        }
        if !state.should_send(command) {
            return Task::none();
        }
        state.pending = true;
        if command != Command::Restore {
            state.may_own_bar = true;
            state.dark_may_hold |= command == Command::Dark;
            if matches!(command, Command::Frame(_)) {
                state.last_frame_request = Some(Instant::now());
            }
        }
        Task::perform(googlebook_light_bar::send(command), move |result| {
            Message::LightBarDone(command, result)
        })
    }
}

impl State {
    fn should_send(&self, command: Command) -> bool {
        match command {
            Command::Dark => !self.dark_failed && self.applied != Some(Command::Dark),
            Command::Restore => self.may_own_bar,
            Command::Frame(_) => self.last_write.is_none_or(|at| {
                at.elapsed()
                    >= if self.applied == Some(command) {
                        Duration::from_secs(4)
                    } else {
                        Duration::from_millis(180)
                    }
            }),
        }
    }
}

fn monitor(serial: u64) -> impl iced::futures::Stream<Item = Message> + use<> {
    use iced::futures::SinkExt;
    use tokio::io::AsyncReadExt;
    let target = serial.to_string();
    iced::stream::channel(2, async move |mut sender| {
        loop {
            let child = tokio::process::Command::new("pw-record")
                .kill_on_drop(true)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .args([
                    "--target",
                    &target,
                    "--properties",
                    "{ stream.capture.sink = true node.passive = true node.dont-fallback = true node.linger = true node.dont-move = true }",
                    "--rate",
                    "8000",
                    "--channels",
                    "2",
                    "--format",
                    "s16",
                    "--latency",
                    "200ms",
                    "--raw",
                    "-",
                ])
                .spawn();
            if let Ok(mut child) = child
                && let Some(mut output) = child.stdout.take()
            {
                let mut samples = [0; 6400];
                while output.read_exact(&mut samples).await.is_ok() {
                    let peak = samples
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|&pair| i16::from_ne_bytes(pair).unsigned_abs())
                        .max()
                        .unwrap_or_default();
                    let percent = if peak < 256 {
                        0
                    } else {
                        (100.0 * (f32::from(peak) / 32768.0).sqrt()) as u8
                    };
                    if sender
                        .send(Message::LightBarPeak(serial, percent))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            }
            if sender.send(Message::LightBarPeak(serial, 0)).await.is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_settles_without_frame_renewal_and_animation_waits_after_completion() {
        let mut state = State::default();
        assert!(state.should_send(Command::Dark));
        state.applied = Some(Command::Dark);
        state.last_write = Some(Instant::now() - Duration::from_secs(20));
        state.may_own_bar = true;
        assert!(!state.should_send(Command::Dark));
        assert!(state.should_send(Command::Restore));

        let frame = Command::Frame(Frame {
            brightness: 128,
            segments: [[255, 0, 0]; 4],
        });
        state.last_write = Some(Instant::now());
        assert!(!state.should_send(frame));
        state.last_write = Some(Instant::now() - Duration::from_millis(180));
        assert!(state.should_send(frame));
    }
}
