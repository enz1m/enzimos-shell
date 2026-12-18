use super::{Message, Shell};
use enzimos_shell::googlebook_light_bar::{self, Command, Frame, Mode, Outcome};
use iced::{Subscription, Task};
use std::time::{Duration, Instant};

#[path = "light_bar_spectrum.rs"]
mod spectrum;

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
    peak: Option<(Instant, u64, (u8, [u8; 3]))>,
    preferences: Option<googlebook_light_bar::Preferences>,
    panel_asleep: bool,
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
        let period = if self.light_bar_charging() {
            Duration::from_millis(300)
        } else if audio.is_some() {
            // Each frame requires a fresh session and policy check on the system bus.
            Duration::from_millis(500)
        } else {
            Duration::from_secs(1)
        };
        let idle = self.light_bar_dark()
            && (self.light_bar.applied == Some(Command::Dark) || self.light_bar.dark_failed);
        let updates = if !idle && (wanted.is_some() || self.light_bar.may_own_bar) {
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

    fn light_bar_dark(&self) -> bool {
        let prefs = self.desired_settings.light_bar;
        prefs.mode == Mode::Off
            || (prefs.mode == Mode::Music
                && !self.light_bar_charging()
                && !(prefs.notifications && self.notification.unread() != 0)
                && (self.light_bar_audio_target().is_none() || self.light_bar.panel_asleep))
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
            .map_or((0, [0; 3]), |(_, _, peak)| peak);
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
        let prefs = self.desired_settings.light_bar;
        let changed = self.light_bar.preferences != Some(prefs);
        self.light_bar.preferences = Some(prefs);
        if self.light_bar_audio_target().is_none() {
            self.light_bar.peak = None;
            self.light_bar.panel_asleep = false;
        }
        if self.light_bar_dark() {
            return self.update_light_bar();
        }
        self.light_bar.dark_failed = false;
        self.light_bar.dark_retry = false;
        if changed {
            return self.update_light_bar();
        }
        Task::none()
    }

    pub(crate) fn light_bar_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::LightBarPeak(target, peak) => {
                if Some(target) != self.light_bar_audio_target() {
                    return Task::none();
                }
                self.light_bar.panel_asleep = peak.is_none();
                self.light_bar.peak = peak.map(|data| (Instant::now(), target, data));
                self.light_bar_sync()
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
                            eprintln!("enzimos-shell: lid light bar: {error}");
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
        let dark = self.light_bar_dark();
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
        let command = if dark {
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

fn panel_awake() -> bool {
    if std::fs::read_to_string("/proc/acpi/button/lid/LID0/state")
        .is_ok_and(|state| state.contains("closed"))
    {
        return false;
    }
    std::fs::read_dir("/sys/class/drm").is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            entry.file_name().to_string_lossy().contains("-eDP-")
                && std::fs::read_to_string(entry.path().join("dpms"))
                    .is_ok_and(|mode| mode.trim() == "On")
        })
    })
}

fn monitor(serial: u64) -> impl iced::futures::Stream<Item = Message> + use<> {
    use iced::futures::SinkExt;
    use tokio::io::AsyncReadExt;
    let target = serial.to_string();
    iced::stream::channel(2, async move |mut sender| {
        loop {
            if !panel_awake() {
                if sender
                    .send(Message::LightBarPeak(serial, None))
                    .await
                    .is_err()
                {
                    return;
                }
                while !panel_awake() {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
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
                let mut spectrum = spectrum::Spectrum::default();
                let mut check = tokio::time::interval_at(
                    tokio::time::Instant::now() + Duration::from_secs(1),
                    Duration::from_secs(1),
                );
                'capture: loop {
                    let read = output.read_exact(&mut samples);
                    tokio::pin!(read);
                    loop {
                        tokio::select! {
                            result = &mut read => {
                                if result.is_err() { break 'capture; }
                                break;
                            }
                            _ = check.tick() => {
                                if !panel_awake() { break 'capture; }
                            }
                        }
                    }
                    let peak = spectrum.analyze(&samples);
                    if sender
                        .send(Message::LightBarPeak(serial, Some(peak)))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            }

            if !panel_awake() {
                continue;
            }
            if sender
                .send(Message::LightBarPeak(serial, Some((0, [0; 3]))))
                .await
                .is_err()
            {
                return;
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    })
}
