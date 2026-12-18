use super::{Message, Shell};
use enzimos_shell::googlebook_light_bar::{self, Command, Frame, Mode, Outcome};
use iced::{Subscription, Task};
use std::time::{Duration, Instant};

#[path = "light_bar_power.rs"]
pub(crate) mod power;
#[path = "light_bar_spectrum.rs"]
mod spectrum;

const MUSIC_PERIOD: Duration = Duration::from_millis(250);
const RENEW: Duration = Duration::from_secs(4);

#[derive(Default)]
pub(crate) struct State {
    applied: Option<Command>,
    pending: bool,
    dropped_music_frame: bool,
    last_write: Option<Instant>,
    retry_at: Option<Instant>,
    failures: u8,
    generation: u64,
    session: bool,
    panel: bool,
    lid: bool,
    awake: bool,
    target: Option<u64>,
    envelope: Envelope,
    preferences: Option<googlebook_light_bar::Preferences>,
    phase: u8,
}

#[derive(Default)]
struct Envelope {
    peak: u8,
    level: u8,
    color: [u8; 3],
    next_color: [u8; 3],
}

impl Envelope {
    fn observe(&mut self, (peak, color): (u8, [u8; 3])) {
        self.peak = self.peak.max(peak);
        if peak != 0 {
            self.next_color = color;
        }
    }

    fn dispatch(&mut self) {
        // Publish hue and level together. An acknowledgement or unrelated Shell
        // event between ticks must not send a partially updated frame.
        self.color = self.next_color;
        self.level = std::mem::take(&mut self.peak).max(self.level / 2);
        if self.level < 4 {
            self.level = 0;
        }
    }
}

impl State {
    fn active(&self) -> bool {
        self.session && self.panel && self.lid && self.awake
    }

    fn power(&mut self, event: power::Event) {
        use power::Event;
        let old = self.active();
        match event {
            Event::Session(value) => self.session = value,
            Event::Panel(value) => self.panel = value,
            Event::Lid(value) => self.lid = value,
            Event::Awake(value) => self.awake = value,
            Event::Backend => {}
        }
        if old != self.active() || matches!(event, Event::Backend) {
            self.generation = self.generation.wrapping_add(1);
            self.applied = None;
            self.dropped_music_frame = false;
            self.last_write = None;
            self.failures = 0;
            self.retry_at = None;
            self.preferences = None;
            self.envelope = Envelope::default();
        }
    }

    fn done(
        &mut self,
        generation: u64,
        command: Command,
        result: Result<Outcome, String>,
        now: Instant,
    ) {
        self.pending = false;
        if generation != self.generation {
            return;
        }
        // A busy lane dropped a frame. Keep the existing capture subscription
        // and the last confirmed state, then sample again on the next tick.
        self.dropped_music_frame =
            matches!(command, Command::Music(_)) && matches!(result, Ok(Outcome::Busy));
        if self.dropped_music_frame {
            return;
        }
        if matches!(result, Ok(Outcome::Applied)) {
            self.applied = Some(command);
            self.last_write = Some(now);
            self.failures = 0;
            self.retry_at = None;
        } else {
            if self.failures == 0
                && let Err(error) = result
            {
                eprintln!("enzimos-shell: lid light bar: {error}");
            }
            self.applied = None;
            self.retry_at = Some(now + Duration::from_millis(250 << self.failures.min(5)));
            self.failures = self.failures.saturating_add(1);
        }
    }

    fn due(&self, command: Command, now: Instant) -> bool {
        if self.pending || self.retry_at.is_some_and(|at| now < at) {
            return false;
        }
        if self.dropped_music_frame && matches!(command, Command::Music(_)) {
            return false;
        }
        if self.applied != Some(command) {
            return true;
        }
        matches!(command, Command::Frame(_) | Command::Music(_))
            && self
                .last_write
                .is_none_or(|last| now.duration_since(last) >= RENEW)
    }
}

impl Shell {
    pub(crate) fn light_bar_subscription(&self) -> Subscription<Message> {
        if !self.light_bar_supported {
            return Subscription::none();
        }
        Subscription::batch([
            Subscription::run(power::panel),
            Subscription::run(power::bus),
            enzimos_shell::session_activity::subscription().map(|state| {
                Message::LightBarPower(power::Event::Session(
                    state == enzimos_shell::session_activity::State::Active,
                ))
            }),
            self.light_bar_work(),
        ])
    }

    fn light_bar_work(&self) -> Subscription<Message> {
        if !self.light_bar.active() {
            return Subscription::none();
        }
        if let Some(deadline) = self.light_bar.retry_at {
            return Subscription::run_with(deadline, |at| {
                let at = *at;
                iced::futures::stream::once(async move {
                    tokio::time::sleep_until(at.into()).await;
                    Message::LightBarRetry
                })
            });
        }
        if self.light_bar_dark() || self.light_bar_frame().is_none() {
            return Subscription::none();
        }
        let audio = self.light_bar_audio_target();
        let period = if self.light_bar_charging() {
            Duration::from_millis(300)
        } else if audio.is_some() {
            MUSIC_PERIOD
        } else {
            Duration::from_secs(1)
        };
        let updates = iced::time::every(period).map(|_| Message::LightBarTick);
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
        if !self.light_bar.active()
            || self.desired_settings.light_bar.mode != Mode::Music
            || self.light_bar_charging()
        {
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
                && self.light_bar_audio_target().is_none())
    }

    fn light_bar_frame(&self) -> Option<Frame> {
        let battery = self.system.battery.as_ref();
        let envelope = &self.light_bar.envelope;
        self.desired_settings.light_bar.frame(
            battery.map(|battery| battery.percent),
            battery.is_some_and(|battery| battery.external_power),
            self.notification.unread() != 0,
            (envelope.level, envelope.color),
            self.light_bar.phase,
        )
    }

    pub(crate) fn light_bar_sync(&mut self) -> Task<Message> {
        if !self.light_bar_supported || !self.light_bar.active() {
            return Task::none();
        }
        let prefs = self.desired_settings.light_bar;
        let target = self.light_bar_audio_target();
        let state = &mut self.light_bar;
        if state.target != target {
            state.target = target;
            state.envelope = Envelope::default();
        }
        if state.preferences != Some(prefs) {
            state.preferences = Some(prefs);
            state.retry_at = None;
            state.failures = 0;
        }
        self.update_light_bar(false)
    }

    pub(crate) fn light_bar_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::LightBarPower(event) => {
                let active = self.light_bar.active();
                self.light_bar.power(event);
                if !self.light_bar.active() {
                    self.light_bar.target = None;
                    if active && self.light_bar.session && self.light_bar.awake {
                        return self.send_light_bar(Command::Dark);
                    }
                    return Task::none();
                }
            }
            Message::LightBarPeak(target, peak) => {
                if Some(target) == self.light_bar_audio_target() {
                    self.light_bar.envelope.observe(peak);
                }
                return Task::none();
            }
            Message::LightBarRetry => self.light_bar.retry_at = None,
            Message::LightBarTick => return self.update_light_bar(true),
            Message::LightBarDone(generation, command, result) => {
                self.light_bar
                    .done(generation, command, result, Instant::now());
                if !self.light_bar.active()
                    && self.light_bar.session
                    && self.light_bar.awake
                    && command != Command::Dark
                {
                    return self.send_light_bar(Command::Dark);
                }
            }
            _ => return Task::none(),
        }
        self.light_bar_sync()
    }

    fn update_light_bar(&mut self, tick: bool) -> Task<Message> {
        if !self.light_bar.active() || self.light_bar.pending {
            return Task::none();
        }
        let prefs = self.desired_settings.light_bar;
        if tick {
            self.light_bar.dropped_music_frame = false;
            if self.light_bar_charging() {
                self.light_bar.phase = (self.light_bar.phase + 1) % 4;
            }
            if self.light_bar.target.is_some() {
                self.light_bar.envelope.dispatch();
            }
        }
        let command = if self.light_bar_dark() {
            Command::Dark
        } else {
            self.light_bar_frame().map_or(Command::Restore, |frame| {
                if prefs.mode == Mode::Music {
                    Command::Music(frame)
                } else {
                    Command::Frame(frame)
                }
            })
        };
        self.send_light_bar(command)
    }

    fn send_light_bar(&mut self, command: Command) -> Task<Message> {
        if !self.light_bar.due(command, Instant::now()) {
            return Task::none();
        }
        self.light_bar.pending = true;
        let generation = self.light_bar.generation;
        Task::perform(googlebook_light_bar::send(command), move |result| {
            Message::LightBarDone(generation, command, result)
        })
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
                    "40ms",
                    "--raw",
                    "-",
                ])
                .spawn();
            if let Ok(mut child) = child
                && let Some(mut output) = child.stdout.take()
            {
                let mut samples = [0; 1280];
                let mut spectrum = spectrum::Spectrum::default();
                while output.read_exact(&mut samples).await.is_ok() {
                    let peak = spectrum.analyze(&samples);
                    if sender
                        .send(Message::LightBarPeak(serial, peak))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            }
            if sender
                .send(Message::LightBarPeak(serial, (0, [0; 3])))
                .await
                .is_err()
            {
                return;
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use power::Event;

    #[test]
    fn short_accents_survive_every_offset_then_decay() {
        for offset in 0..7 {
            let mut env = Envelope::default();
            for index in 0..7 {
                env.observe(if index == offset {
                    (96, [255, 40, 0])
                } else {
                    (0, [0; 3])
                });
            }
            env.dispatch();
            assert_eq!((env.level, env.color), (96, [255, 40, 0]));
            env.dispatch();
            assert_eq!(env.level, 48);
            for _ in 0..5 {
                env.dispatch();
            }
            assert_eq!(env.level, 0);
        }
    }

    #[test]
    fn busy_music_drops_only_one_frame_and_hue_waits_for_dispatch() {
        let now = Instant::now();
        let music = Command::Music(googlebook_light_bar::WHITE);
        let mut state = State {
            pending: true,
            target: Some(51),
            ..State::default()
        };
        state.envelope.observe((80, [240, 32, 16]));
        assert_eq!(state.envelope.color, [0; 3]);
        state.done(state.generation, music, Ok(Outcome::Busy), now);
        assert!(state.retry_at.is_none() && !state.pending);
        assert_eq!(state.target, Some(51));
        assert!(!state.due(music, now));
        assert!(state.due(Command::Dark, now));
        state.dropped_music_frame = false;
        state.envelope.dispatch();
        assert_eq!(state.envelope.color, [240, 32, 16]);
        assert!(state.due(music, now + MUSIC_PERIOD));
    }

    #[test]
    fn dark_registration_survives_denial_and_service_replacement() {
        let mut state = State::default();
        for event in [
            Event::Session(true),
            Event::Panel(true),
            Event::Lid(true),
            Event::Awake(true),
        ] {
            state.power(event);
        }
        let now = Instant::now();
        state.done(state.generation, Command::Dark, Err("denied".into()), now);
        assert!(!state.due(Command::Dark, now));
        assert!(state.due(Command::Dark, now + Duration::from_secs(1)));
        for event in [
            Event::Session(false),
            Event::Panel(false),
            Event::Lid(false),
            Event::Awake(false),
        ] {
            state.power(event);
            assert!(!state.active());
            for wake in [
                Event::Session(true),
                Event::Panel(true),
                Event::Lid(true),
                Event::Awake(true),
            ] {
                state.power(wake);
            }
            assert!(state.active() && state.due(Command::Dark, now));
            state.done(state.generation, Command::Dark, Ok(Outcome::Applied), now);
            assert!(!state.due(Command::Dark, now + Duration::from_secs(60)));
        }
        let previous = state.generation;
        state.power(Event::Backend);
        state.done(previous, Command::Dark, Ok(Outcome::Applied), now);
        assert!(state.due(Command::Dark, now));
    }
}
