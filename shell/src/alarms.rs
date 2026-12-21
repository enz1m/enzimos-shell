//! Keeps the alarms and the running timer that Clock sets, and rings them while Clock is closed.
//!
//! Clock edits them over `dev.enzim.Alarms1`. A kernel timer is armed for the next one that is
//! due and only while there is one, so nothing runs in between.

use crate::{
    bus,
    i18n::{diagnostic, tr},
    notifications::payload,
    system_controls::SystemControls,
};
use chrono::{Datelike, Days, NaiveDate, TimeDelta, TimeZone};
use iced::futures::{SinkExt, StreamExt, channel::mpsc::Sender};
use rustix::time::{
    ClockId, Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, clock_gettime,
    timerfd_create, timerfd_settime,
};
use serde::{Deserialize, Serialize};
use std::{
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::unix::AsyncFd,
    sync::{mpsc, oneshot},
};

pub const SERVICE: &str = "dev.enzim.Alarms1";
pub const PATH: &str = "/dev/enzim/Alarms1";
pub const CLIENT: &str = "dev.enzim.Clock";
const MAX_ALARMS: usize = 64;
const MAX_LABEL: usize = 64;
const MAX_TIMER: u64 = 100 * 60 * 60 * 1000;
const MINUTE: i64 = 60_000;
/// How late an alarm may still ring after sleep or a sign-in, and how long one rings.
const RING: i64 = 10 * MINUTE;
const SNOOZE: i64 = 10 * MINUTE;

const SOUNDS: [(&str, &str); 4] = [
    ("alarm", "alarm-clock-elapsed.oga"),
    ("ringtone", "phone-incoming-call.oga"),
    ("bell", "bell.oga"),
    ("chime", "complete.oga"),
];

/// An alarm as Clock sends and reads it. Bit 0 of `days` is Monday; without days it rings once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, zbus::zvariant::Type)]
pub struct Alarm {
    pub id: u32,
    pub hour: u8,
    pub minute: u8,
    pub days: u8,
    pub label: String,
    pub sound: String,
    pub enabled: bool,
}

impl Alarm {
    fn validate(mut self) -> Option<Self> {
        self.label = payload::text(self.label.trim(), MAX_LABEL, false).ok()?;
        (self.hour < 24
            && self.minute < 60
            && self.days < 128
            && SOUNDS.iter().any(|(key, _)| *key == self.sound))
        .then_some(self)
    }

    fn on<Tz: TimeZone>(&self, zone: &Tz, date: NaiveDate) -> Option<i64> {
        if self.days != 0 && self.days & (1 << date.weekday().num_days_from_monday()) == 0 {
            return None;
        }
        let mut local = date.and_hms_opt(self.hour.into(), self.minute.into(), 0)?;
        // A time the clocks skip rings as soon as they have moved on; one they repeat, the
        // first time.
        for _ in 0..24 * 60 {
            if let Some(time) = zone.from_local_datetime(&local).earliest() {
                return Some(time.timestamp_millis());
            }
            local += TimeDelta::minutes(1);
        }
        None
    }

    fn next<Tz: TimeZone>(&self, zone: &Tz, after: i64) -> Option<i64> {
        let day = zone.timestamp_millis_opt(after).single()?.date_naive();
        (0..=8)
            .filter_map(|days| self.on(zone, day.checked_add_days(Days::new(days))?))
            .find(|time| *time > after)
    }

    fn last<Tz: TimeZone>(&self, zone: &Tz, until: i64) -> Option<i64> {
        let day = zone.timestamp_millis_opt(until).single()?.date_naive();
        (0..=8)
            .filter_map(|days| self.on(zone, day.checked_sub_days(Days::new(days))?))
            .find(|time| *time <= until)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Source {
    Alarm(u32),
    Timer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Snooze,
    Dismiss,
    TurnOff,
}

/// What the notification centre shows for an alarm or timer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub source: Source,
    pub label: String,
    /// When it was due, in milliseconds since the epoch.
    pub at: i64,
    pub repeats: bool,
    pub muted: bool,
}

/// A card for the lock screen. The ID is 0 for the timer, which cannot snooze.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, zbus::zvariant::Type)]
pub struct Ringing {
    pub id: u32,
    pub label: String,
    pub at: i64,
    pub muted: bool,
}

impl From<&Card> for Ringing {
    fn from(card: &Card) -> Self {
        Self {
            id: match card.source {
                Source::Alarm(id) => id,
                Source::Timer => 0,
            },
            label: card.title(),
            at: card.at,
            muted: card.muted,
        }
    }
}

impl Card {
    pub fn title(&self) -> String {
        match (self.source, self.label.is_empty()) {
            (Source::Timer, _) => tr("shell-alarm-timer").into(),
            (Source::Alarm(_), true) => tr("shell-alarm").into(),
            (Source::Alarm(_), false) => self.label.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    Ring(Card),
    Missed(Card),
    Stop(Source),
    /// The running timer, or none.
    Timer(Option<Countdown>),
}

/// The running timer: its end since the epoch and its length, in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Countdown {
    pub end: i64,
    pub total: i64,
}

impl Countdown {
    pub fn left(self) -> Duration {
        let left = self.end - Now::read().wall;
        Duration::from_millis(u64::try_from(left).unwrap_or_default())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    alarm: Alarm,
    /// Everything due up to this time has rung or was missed.
    since: i64,
    snoozed: Option<i64>,
}

impl Entry {
    fn on(&self) -> bool {
        self.alarm.enabled || self.snoozed.is_some()
    }
    fn next<Tz: TimeZone>(&self, zone: &Tz) -> Option<i64> {
        self.snoozed.or_else(|| {
            self.alarm
                .enabled
                .then(|| self.alarm.next(zone, self.since))?
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Ring {
    label: String,
    source: Source,
    sound: String,
    repeats: bool,
    at: i64,
    until: i64,
}

impl Ring {
    fn card(&self, muted: bool) -> Card {
        Card {
            source: self.source,
            label: self.label.clone(),
            at: self.at,
            repeats: self.repeats,
            muted,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Timer {
    end: i64,
    #[serde(default)]
    total: i64,
    /// The end on the clock that runs through sleep and ignores changes of the time of day.
    #[serde(skip)]
    boot_end: Option<i64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Book {
    alarms: Vec<Entry>,
    timer: Option<Timer>,
    rings: Vec<Ring>,
}

#[derive(Clone, Copy)]
struct Now {
    wall: i64,
    boot: i64,
}

impl Now {
    fn read() -> Self {
        let boot = clock_gettime(ClockId::Boottime);
        Self {
            wall: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64,
            boot: boot.tv_sec * 1000 + boot.tv_nsec / 1_000_000,
        }
    }
}

impl Timer {
    fn new(length: i64, now: Now) -> Self {
        Self {
            end: now.wall + length,
            total: length,
            boot_end: Some(now.boot + length),
        }
    }
}

impl Book {
    fn countdown(&self) -> Option<Countdown> {
        self.timer.as_ref().map(|timer| Countdown {
            end: timer.end,
            total: timer.total,
        })
    }

    /// Adds to the running timer, or stops it.
    fn adjust_timer(&mut self, more: Option<i64>) {
        match (more, &mut self.timer) {
            (Some(more), Some(timer)) if timer.total + more <= MAX_TIMER as i64 => {
                timer.end += more;
                timer.total += more;
                timer.boot_end = timer.boot_end.map(|end| end + more);
            }
            (Some(_), _) => {}
            (None, timer) => *timer = None,
        }
    }

    fn advance<Tz: TimeZone>(&mut self, now: Now, zone: &Tz) -> Vec<Notice> {
        let wall = now.wall;
        let mut notices = Vec::new();
        self.rings.retain(|ring| {
            // A clock set back must not make it ring for longer.
            let over = !(ring.at - RING..ring.until).contains(&wall);
            if over {
                notices.extend([Notice::Stop(ring.source), Notice::Missed(ring.card(false))]);
            }
            !over
        });
        let mut due = Vec::new();
        for entry in &mut self.alarms {
            // The clock was set back.
            if entry.since > wall + MINUTE {
                entry.since = wall;
            }
            entry.snoozed = entry.snoozed.map(|at| at.min(wall + SNOOZE));
            let at = if let Some(at) = entry.snoozed {
                (at <= wall).then_some(at)
            } else if !entry.alarm.enabled {
                None
            } else if entry.alarm.days == 0 {
                entry.alarm.next(zone, entry.since).filter(|at| *at <= wall)
            } else {
                entry.alarm.last(zone, wall).filter(|at| *at > entry.since)
            };
            let Some(at) = at else { continue };
            entry.snoozed = None;
            entry.since = wall;
            entry.alarm.enabled &= entry.alarm.days != 0;
            due.push(Ring {
                label: entry.alarm.label.clone(),
                source: Source::Alarm(entry.alarm.id),
                sound: entry.alarm.sound.clone(),
                repeats: entry.alarm.days != 0,
                at,
                until: wall + RING,
            });
        }
        if let Some(timer) = &mut self.timer {
            let boot_end = *timer.boot_end.get_or_insert(now.boot + timer.end - wall);
            let end = wall + boot_end - now.boot;
            // The two clocks are read one after the other and differ slightly.
            if (end - timer.end).abs() > 1000 {
                timer.end = end;
            }
            if boot_end <= now.boot {
                due.push(Ring {
                    label: String::new(),
                    source: Source::Timer,
                    sound: SOUNDS[0].0.into(),
                    repeats: false,
                    at: timer.end,
                    until: wall + RING,
                });
                self.timer = None;
            }
        }
        for ring in due {
            if wall - ring.at > RING {
                notices.push(Notice::Missed(ring.card(false)));
            } else {
                self.rings.retain(|old| old.source != ring.source);
                self.rings.push(ring);
            }
        }
        notices
    }

    fn wake<Tz: TimeZone>(&self, zone: &Tz) -> Option<i64> {
        self.alarms
            .iter()
            .filter_map(|entry| entry.next(zone))
            .chain(self.timer.iter().map(|timer| timer.end))
            .chain(self.rings.iter().map(|ring| ring.until))
            .min()
    }

    fn set(&mut self, alarm: Alarm, now: Now) -> Result<u32, zbus::fdo::Error> {
        let mut alarm = alarm
            .validate()
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs("Invalid alarm".into()))?;
        let index = self
            .alarms
            .iter()
            .position(|entry| alarm.id != 0 && entry.alarm.id == alarm.id);
        if index.is_none() && alarm.id != 0 {
            return Err(zbus::fdo::Error::InvalidArgs("Unknown alarm".into()));
        }
        if index.is_none() {
            if self.alarms.len() >= MAX_ALARMS {
                return Err(zbus::fdo::Error::LimitsExceeded("Too many alarms".into()));
            }
            alarm.id = (1..)
                .find(|id| self.alarms.iter().all(|entry| entry.alarm.id != *id))
                .unwrap_or(1);
        }
        let id = alarm.id;
        let entry = Entry {
            alarm,
            since: now.wall,
            snoozed: None,
        };
        match index {
            Some(index) => self.alarms[index] = entry,
            None => self.alarms.push(entry),
        }
        Ok(id)
    }

    fn answer(&mut self, source: Source, answer: Answer, now: Now) {
        let ringing = self.rings.iter().any(|ring| ring.source == source);
        if source == Source::Timer && ringing && answer == Answer::Snooze {
            self.timer = Some(Timer::new(MINUTE, now));
        }
        if let Source::Alarm(id) = source
            && let Some(entry) = self.alarms.iter_mut().find(|entry| entry.alarm.id == id)
        {
            match answer {
                Answer::Snooze if ringing => entry.snoozed = Some(now.wall + SNOOZE),
                Answer::TurnOff => entry.alarm.enabled = false,
                Answer::Snooze | Answer::Dismiss => {}
            }
        }
    }

    fn list<Tz: TimeZone>(&self, zone: &Tz) -> Vec<Listed> {
        self.alarms
            .iter()
            .map(|entry| {
                let mut alarm = entry.alarm.clone();
                alarm.enabled = entry.on();
                (
                    alarm,
                    entry.next(zone).unwrap_or_default(),
                    entry.snoozed.is_some(),
                )
            })
            .collect()
    }
}

/// An alarm, when it rings next (0 when off) and whether that is a snooze.
type Listed = (Alarm, i64, bool);

enum Request {
    List(oneshot::Sender<(Vec<Listed>, bool)>),
    Set(Alarm, oneshot::Sender<zbus::fdo::Result<u32>>),
    Remove(u32, oneshot::Sender<zbus::fdo::Result<()>>),
    Timer(u64, oneshot::Sender<zbus::fdo::Result<()>>),
    TimerLeft(oneshot::Sender<u64>),
    AdjustTimer(Option<i64>),
    Preview(String),
    Ringing(oneshot::Sender<Vec<Ringing>>),
    Answer(Source, Answer),
    Muted(bool),
    Repeat,
}

static REQUESTS: Mutex<Option<mpsc::UnboundedSender<Request>>> = Mutex::new(None);

fn request(request: Request) {
    if let Some(requests) = REQUESTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        let _ = requests.send(request);
    }
}

/// Answers the card of a ringing alarm or timer.
pub fn answer(source: Source, answer: Answer) {
    request(Request::Answer(source, answer));
}

/// Gives the running timer one more minute.
pub fn extend_timer() {
    request(Request::AdjustTimer(Some(MINUTE)));
}

pub fn stop_timer() {
    request(Request::AdjustTimer(None));
}

/// Shows what is ringing again, after the notification service restarted.
pub fn repeat() {
    request(Request::Repeat);
}

struct Api {
    requests: mpsc::UnboundedSender<Request>,
    trusted: Mutex<Option<String>>,
}

impl Api {
    async fn ask<T>(
        &self,
        request: impl FnOnce(oneshot::Sender<T>) -> Request,
    ) -> zbus::fdo::Result<T> {
        let (sender, receiver) = oneshot::channel();
        let gone = || zbus::fdo::Error::Failed("Alarms stopped".into());
        self.requests.send(request(sender)).map_err(|_| gone())?;
        receiver.await.map_err(|_| gone())
    }

    /// The lock screen answers too. No other sandboxed app may.
    async fn authorize_answer(
        &self,
        connection: &zbus::Connection,
        header: &zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<()> {
        if let Some(sender) = header.sender() {
            let pid = caller(connection, sender).await?;
            if !Path::new(&format!("/proc/{pid}/root/.flatpak-info")).exists() {
                return Ok(());
            }
        }
        self.authorize(connection, header).await
    }

    async fn authorize(
        &self,
        connection: &zbus::Connection,
        header: &zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<()> {
        let denied = || zbus::fdo::Error::AccessDenied("Only Clock can change alarms".into());
        let sender = header.sender().ok_or_else(denied)?;
        let trusted = |sender: &str| {
            self.trusted
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_deref()
                == Some(sender)
        };
        if trusted(sender.as_str()) {
            return Ok(());
        }
        let pid = caller(connection, sender).await?;
        let clock = tokio::task::spawn_blocking(move || is_clock(pid))
            .await
            .unwrap_or(false);
        if !clock {
            return Err(denied());
        }
        *self.trusted.lock().unwrap_or_else(PoisonError::into_inner) = Some(sender.to_string());
        Ok(())
    }
}

async fn caller(
    connection: &zbus::Connection,
    sender: &zbus::names::UniqueName<'_>,
) -> zbus::fdo::Result<u32> {
    zbus::fdo::DBusProxy::new(connection)
        .await?
        .get_connection_unix_process_id(sender.clone().into())
        .await
}

/// The first ring of the session's Shell, after every change.
pub fn ringing() -> impl iced::futures::Stream<Item = Option<Ringing>> {
    iced::stream::channel(4, async |mut output| {
        let _ = watch(&mut output).await;
    })
}

async fn watch(output: &mut Sender<Option<Ringing>>) -> zbus::Result<()> {
    let connection = zbus::Connection::session().await?;
    let bus = zbus::fdo::DBusProxy::new(&connection).await?;
    let mut owners = bus
        .receive_name_owner_changed_with_args(&[(0, SERVICE)])
        .await?;
    let proxy = zbus::Proxy::new(&connection, SERVICE, PATH, SERVICE).await?;
    let mut changes = proxy.receive_signal("Changed").await?;
    loop {
        let ringing: Vec<Ringing> = proxy.call("Ringing", &()).await.unwrap_or_default();
        if output.send(ringing.into_iter().next()).await.is_err() {
            return Ok(());
        }
        tokio::select! {
            Some(_) = changes.next() => {}
            Some(_) = owners.next() => {}
            else => return Ok(()),
        }
    }
}

/// Answers a ring of the session's Shell from another process.
pub async fn reply(id: u32, snooze: bool) -> zbus::Result<()> {
    let connection = zbus::Connection::session().await?;
    zbus::Proxy::new(&connection, SERVICE, PATH, SERVICE)
        .await?
        .call("Answer", &(id, snooze))
        .await
}

/// Flatpak writes `.flatpak-info` into the sandbox, and into the one of the proxy that carries
/// its bus messages. A preview also accepts a Clock built from source.
fn is_clock(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/root/.flatpak-info")) {
        Ok(info) => info
            .lines()
            .skip_while(|line| *line != "[Application]")
            .skip(1)
            .take_while(|line| !line.starts_with('['))
            .any(|line| line.strip_prefix("name=") == Some(CLIENT)),
        Err(_) => {
            crate::desktop_session::mode().nested()
                && std::fs::read_link(format!("/proc/{pid}/exe"))
                    .is_ok_and(|exe| exe.file_name().is_some_and(|name| name == "enzim-clock"))
        }
    }
}

#[zbus::interface(name = "dev.enzim.Alarms1")]
impl Api {
    /// The alarms, and whether the sound is off while one of them is on.
    async fn list(
        &self,
        #[zbus(connection)] connection: &zbus::Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<(Vec<Listed>, bool)> {
        self.authorize(connection, &header).await?;
        self.ask(Request::List).await
    }

    /// Adds the alarm when its ID is 0, else replaces the one with that ID.
    async fn set(
        &self,
        alarm: Alarm,
        #[zbus(connection)] connection: &zbus::Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<u32> {
        self.authorize(connection, &header).await?;
        self.ask(|reply| Request::Set(alarm, reply)).await?
    }

    async fn remove(
        &self,
        id: u32,
        #[zbus(connection)] connection: &zbus::Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<()> {
        self.authorize(connection, &header).await?;
        self.ask(|reply| Request::Remove(id, reply)).await?
    }

    /// Rings after `remaining` milliseconds. 0 cancels the timer and stops its ringing.
    async fn set_timer(
        &self,
        remaining: u64,
        #[zbus(connection)] connection: &zbus::Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<()> {
        self.authorize(connection, &header).await?;
        if remaining > MAX_TIMER {
            return Err(zbus::fdo::Error::InvalidArgs("Timer is too long".into()));
        }
        self.ask(|reply| Request::Timer(remaining, reply)).await?
    }

    /// The milliseconds left on the running timer, 0 without one.
    async fn timer(
        &self,
        #[zbus(connection)] connection: &zbus::Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<u64> {
        self.authorize(connection, &header).await?;
        self.ask(Request::TimerLeft).await
    }

    /// Plays a sound once. An empty name stops it.
    async fn preview(
        &self,
        sound: String,
        #[zbus(connection)] connection: &zbus::Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<()> {
        self.authorize(connection, &header).await?;
        let _ = self.requests.send(Request::Preview(sound));
        Ok(())
    }

    /// What rings now, first the one whose sound plays.
    async fn ringing(
        &self,
        #[zbus(connection)] connection: &zbus::Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<Vec<Ringing>> {
        self.authorize_answer(connection, &header).await?;
        self.ask(Request::Ringing).await
    }

    /// Dismisses what rings, or snoozes it.
    async fn answer(
        &self,
        id: u32,
        snooze: bool,
        #[zbus(connection)] connection: &zbus::Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<()> {
        self.authorize_answer(connection, &header).await?;
        let source = if id == 0 {
            Source::Timer
        } else {
            Source::Alarm(id)
        };
        let answer = if snooze {
            Answer::Snooze
        } else {
            Answer::Dismiss
        };
        let _ = self.requests.send(Request::Answer(source, answer));
        Ok(())
    }

    #[zbus(signal)]
    async fn changed(emitter: &zbus::object_server::SignalEmitter<'_>) -> zbus::Result<()>;
}

async fn muted() -> bool {
    SystemControls::from_environment()
        .output_audio()
        .await
        .is_some_and(|audio| audio.muted || audio.percent == 0)
}

async fn play(sound: &str) {
    let file = SOUNDS
        .iter()
        .find(|(key, _)| *key == sound)
        .map_or(SOUNDS[0].1, |(_, file)| file);
    let _ = tokio::process::Command::new("/usr/bin/pw-play")
        .args(["--media-role", "Alarm"])
        .arg(format!("/usr/share/sounds/freedesktop/stereo/{file}"))
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await;
}

/// A sound that stops when this is dropped.
struct Player {
    sound: String,
    task: tokio::task::JoinHandle<()>,
}

impl Player {
    fn once(sound: String) -> Self {
        let name = sound.clone();
        Self {
            sound,
            task: tokio::spawn(async move { play(&name).await }),
        }
    }
    fn ringing(sound: String, requests: mpsc::UnboundedSender<Request>) -> Self {
        let name = sound.clone();
        Self {
            sound,
            task: tokio::spawn(async move {
                loop {
                    let _ = requests.send(Request::Muted(muted().await));
                    let pause = tokio::time::sleep(Duration::from_secs(2));
                    tokio::join!(play(&name), pause);
                }
            }),
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Fires at a time of day, and at once when the clock is set.
#[allow(unsafe_code, reason = "Register the owned timer descriptor with Tokio")]
fn arm(at: i64) -> std::io::Result<AsyncFd<OwnedFd>> {
    let timer = timerfd_create(
        TimerfdClockId::Realtime,
        TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK,
    )?;
    let at = at.max(1);
    timerfd_settime(
        &timer,
        TimerfdTimerFlags::ABSTIME | TimerfdTimerFlags::CANCEL_ON_SET,
        &Itimerspec {
            it_interval: Timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            it_value: Timespec {
                tv_sec: at / 1000,
                tv_nsec: at % 1000 * 1_000_000,
            },
        },
    )?;
    // SAFETY: AsyncFd owns the timer, so the descriptor stays open while it is registered.
    unsafe { AsyncFd::register(timer) }.map_err(Into::into)
}

async fn fired(timer: Option<&AsyncFd<OwnedFd>>) {
    match timer {
        Some(timer) => drop(timer.readable().await),
        None => std::future::pending().await,
    }
}

async fn zone_changes() -> Option<zbus::MessageStream> {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.timedate1")
        .ok()?
        .interface("org.freedesktop.DBus.Properties")
        .ok()?
        .member("PropertiesChanged")
        .ok()?
        .build();
    zbus::MessageStream::for_match_rule(rule, &bus::system().await?, Some(4))
        .await
        .ok()
}

async fn zone_changed(changes: &mut Option<zbus::MessageStream>) {
    let Some(stream) = changes else {
        return std::future::pending().await;
    };
    if stream.next().await.is_none() {
        *changes = None;
    }
    // chrono rereads the local zone at most once a second.
    tokio::time::sleep(Duration::from_secs(1)).await;
}

fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(".local/state")))?;
    Some(base.join("enzimos/alarms.json"))
}

/// Serves the alarms for as long as the stream is held and yields what to show. A Shell without
/// a notification service could not show them.
pub fn subscription() -> iced::Subscription<Notice> {
    if !crate::desktop_session::mode().managed() {
        return iced::Subscription::none();
    }
    iced::Subscription::run(|| {
        iced::stream::channel(8, async |mut output| {
            loop {
                if let Err(error) = serve(&mut output).await {
                    eprintln!("enzimos-shell alarms: {error}");
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        })
    })
}

async fn serve(output: &mut Sender<Notice>) -> Result<(), String> {
    let (requests, mut incoming) = mpsc::unbounded_channel();
    let api = Api {
        requests: requests.clone(),
        trusted: Mutex::default(),
    };
    let failed = |error: zbus::Error| error.to_string();
    let connection = zbus::connection::Builder::session()
        .and_then(|builder| builder.serve_at(PATH, api))
        .map_err(failed)?
        .build()
        .await
        .map_err(failed)?;
    // Another session of the same user may ring the alarms; wait until it ends.
    let bus = zbus::fdo::DBusProxy::new(&connection)
        .await
        .map_err(failed)?;
    let mut acquired = bus.receive_name_acquired().await.map_err(failed)?;
    connection
        .request_name_with_flags(SERVICE, Default::default())
        .await
        .map_err(failed)?;
    loop {
        let signal = acquired
            .next()
            .await
            .ok_or_else(|| diagnostic("shell-no-session-bus"))?;
        if signal.args().is_ok_and(|args| args.name == SERVICE) {
            break;
        }
    }
    let path = path().ok_or("no state directory")?;
    let mut book: Book = std::fs::read(&path)
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default();
    *REQUESTS.lock().unwrap_or_else(PoisonError::into_inner) = Some(requests.clone());
    let interface = connection
        .object_server()
        .interface::<_, Api>(PATH)
        .await
        .map_err(failed)?;
    let mut saved = serde_json::to_vec(&book).unwrap_or_default();
    let mut shown: Vec<Card> = Vec::new();
    let mut told = None;
    let mut quiet = false;
    let mut player: Option<Player> = None;
    // Plays for as long as it is held.
    let mut _preview: Option<Player> = None;
    let mut zones: Option<zbus::MessageStream> = None;
    loop {
        for notice in book.advance(Now::read(), &chrono::Local) {
            if let Notice::Stop(source) = &notice {
                shown.retain(|card| card.source != *source);
            }
            let _ = output.send(notice).await;
        }
        for source in shown
            .iter()
            .map(|card| card.source)
            .filter(|source| book.rings.iter().all(|ring| ring.source != *source))
            .collect::<Vec<_>>()
        {
            shown.retain(|card| card.source != source);
            let _ = output.send(Notice::Stop(source)).await;
        }
        let countdown = book.countdown();
        if told != Some(countdown) {
            told = Some(countdown);
            let _ = output.send(Notice::Timer(countdown)).await;
        }
        if book.rings.is_empty() {
            player = None;
        } else if player
            .as_ref()
            .is_none_or(|player| player.sound != book.rings[0].sound)
        {
            _preview = None;
            quiet = muted().await;
            player = Some(Player::ringing(
                book.rings[0].sound.clone(),
                requests.clone(),
            ));
        }
        let cards: Vec<_> = book.rings.iter().map(|ring| ring.card(quiet)).collect();
        for card in cards.iter().filter(|card| !shown.contains(card)) {
            let _ = output.send(Notice::Ring(card.clone())).await;
        }
        let mut changed = shown != cards;
        shown = cards;
        let state = serde_json::to_vec(&book).unwrap_or_default();
        if state != saved {
            if let Err(error) = enzui_core::atomic_state::save_atomic_raw(&path, &state) {
                eprintln!("enzimos-shell alarms: {error}");
            }
            saved = state;
            changed = true;
        }
        if changed {
            let _ = Api::changed(interface.signal_emitter()).await;
        }
        let wake = book.wake(&chrono::Local);
        let timer = wake.map(arm).transpose().map_err(|e| e.to_string())?;
        if wake.is_none() {
            zones = None;
        } else if zones.is_none() {
            zones = zone_changes().await;
        }
        tokio::select! {
            () = fired(timer.as_ref()) => {}
            () = zone_changed(&mut zones) => {}
            () = connection.closed() => return Err(diagnostic("shell-no-session-bus").into()),
            Some(request) = incoming.recv() => {
                let now = Now::read();
                match request {
                    Request::List(reply) => {
                        let on = book.alarms.iter().any(Entry::on);
                        let _ = reply.send((book.list(&chrono::Local), on && muted().await));
                    }
                    Request::Set(alarm, reply) => {
                        let result = book.set(alarm, now);
                        if let Ok(id) = result {
                            book.rings.retain(|ring| ring.source != Source::Alarm(id));
                        }
                        let _ = reply.send(result);
                    }
                    Request::Remove(id, reply) => {
                        book.alarms.retain(|entry| entry.alarm.id != id);
                        book.rings.retain(|ring| ring.source != Source::Alarm(id));
                        let _ = reply.send(Ok(()));
                    }
                    Request::Timer(remaining, reply) => {
                        let remaining = remaining as i64;
                        book.rings.retain(|ring| ring.source != Source::Timer);
                        book.timer = (remaining > 0).then(|| Timer::new(remaining, now));
                        let _ = reply.send(Ok(()));
                    }
                    Request::TimerLeft(reply) => {
                        let left = book.countdown().map_or(0, |timer| timer.end - now.wall);
                        let _ = reply.send(u64::try_from(left).unwrap_or_default());
                    }
                    Request::AdjustTimer(more) => book.adjust_timer(more),
                    Request::Preview(sound) => {
                        _preview = (!sound.is_empty() && player.is_none())
                            .then(|| Player::once(sound));
                    }
                    Request::Ringing(reply) => {
                        let _ = reply.send(shown.iter().map(Ringing::from).collect());
                    }
                    Request::Answer(source, answer) => {
                        book.answer(source, answer, now);
                        book.rings.retain(|ring| ring.source != source);
                    }
                    Request::Muted(muted) => quiet = muted,
                    Request::Repeat => shown.clear(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, FixedOffset, MappedLocalTime, NaiveDateTime};

    /// An hour ahead of UTC, and two between the last Sundays of March and October 2026.
    #[derive(Clone)]
    struct Zone;

    impl TimeZone for Zone {
        type Offset = FixedOffset;
        fn from_offset(_: &FixedOffset) -> Self {
            Self
        }
        fn offset_from_local_date(&self, date: &NaiveDate) -> MappedLocalTime<FixedOffset> {
            self.offset_from_local_datetime(&date.and_hms_opt(12, 0, 0).unwrap())
        }
        fn offset_from_local_datetime(
            &self,
            local: &NaiveDateTime,
        ) -> MappedLocalTime<FixedOffset> {
            let valid: Vec<_> = [2, 1]
                .map(|hours| FixedOffset::east_opt(hours * 3600).unwrap())
                .into_iter()
                .filter(|offset| self.offset_from_utc_datetime(&(*local - *offset)) == *offset)
                .collect();
            match valid[..] {
                [] => MappedLocalTime::None,
                [one] => MappedLocalTime::Single(one),
                [first, second, ..] => MappedLocalTime::Ambiguous(first, second),
            }
        }
        fn offset_from_utc_date(&self, date: &NaiveDate) -> FixedOffset {
            self.offset_from_utc_datetime(&date.and_hms_opt(12, 0, 0).unwrap())
        }
        fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> FixedOffset {
            let summer =
                "2026-03-29T01:00:00".parse().unwrap()..="2026-10-25T00:59:59.999".parse().unwrap();
            FixedOffset::east_opt(if summer.contains(utc) { 7200 } else { 3600 }).unwrap()
        }
    }

    fn utc(time: &str) -> i64 {
        DateTime::parse_from_rfc3339(&format!("{time}:00Z"))
            .unwrap()
            .timestamp_millis()
    }

    fn at(time: &str) -> Now {
        let wall = utc(time);
        Now { wall, boot: wall }
    }

    fn alarm(hour: u8, minute: u8, days: u8) -> Alarm {
        Alarm {
            id: 0,
            hour,
            minute,
            days,
            label: String::new(),
            sound: "alarm".into(),
            enabled: true,
        }
    }

    fn missed(notices: &[Notice]) -> usize {
        notices
            .iter()
            .filter(|notice| matches!(notice, Notice::Missed(_)))
            .count()
    }

    #[test]
    fn alarms_follow_the_clock_and_ring_late_only_shortly() {
        // The night the clocks go forward has no 02:30; it rings when they have moved.
        let daily = alarm(2, 30, 127);
        let next = |after| daily.next(&Zone, utc(after)).unwrap();
        assert_eq!(next("2026-03-28T12:00"), utc("2026-03-29T01:00"));
        assert_eq!(next("2026-03-29T12:00"), utc("2026-03-30T00:30"));
        // The night they go back has two; only the first rings.
        assert_eq!(next("2026-10-24T12:00"), utc("2026-10-25T00:30"));
        assert_eq!(next("2026-10-25T00:30"), utc("2026-10-26T01:30"));

        // Weekdays at 07:00, first seen again after a weekend and a little late.
        let mut book = Book::default();
        let id = book
            .set(alarm(7, 0, 0b1_1111), at("2026-01-02T12:00"))
            .unwrap();
        assert_eq!(book.wake(&Zone), Some(utc("2026-01-05T06:00")));
        assert_eq!(missed(&book.advance(at("2026-01-06T06:09"), &Zone)), 0);
        assert_eq!(book.rings[0].at, utc("2026-01-06T06:00"));
        // Snoozing rings again after ten minutes; nobody answering makes it missed.
        let now = at("2026-01-06T06:10");
        book.answer(Source::Alarm(id), Answer::Snooze, now);
        book.rings.clear();
        assert_eq!(book.wake(&Zone), Some(utc("2026-01-06T06:20")));
        book.advance(at("2026-01-06T06:20"), &Zone);
        assert_eq!(book.rings.len(), 1);
        assert_eq!(missed(&book.advance(at("2026-01-06T06:30"), &Zone)), 1);
        assert!(book.rings.is_empty());
        assert_eq!(book.wake(&Zone), Some(utc("2026-01-07T06:00")));

        // A single alarm that passed long ago is missed once and turns off.
        let mut book = Book::default();
        book.set(alarm(7, 0, 0), at("2026-01-02T12:00")).unwrap();
        assert_eq!(missed(&book.advance(at("2026-01-03T06:11"), &Zone)), 1);
        assert!(book.rings.is_empty() && !book.alarms[0].alarm.enabled);
        assert_eq!(book.wake(&Zone), None);

        // A timer keeps its length when the time of day is set.
        let start = at("2026-01-02T12:00");
        book.timer = Some(Timer::new(4 * MINUTE, start));
        book.adjust_timer(Some(MINUTE));
        let set = |minutes: i64| Now {
            wall: start.wall - 60 * MINUTE + minutes * MINUTE,
            boot: start.boot + minutes * MINUTE,
        };
        book.advance(set(4), &Zone);
        assert!(book.rings.is_empty());
        book.advance(set(5), &Zone);
        assert_eq!(book.rings[0].source, Source::Timer);
    }
}
