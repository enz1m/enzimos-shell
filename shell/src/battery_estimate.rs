//! Battery time remaining from recent average power, rather than UPower's
//! `TimeToEmpty`, which divides the energy left by the firmware's
//! instantaneous rate and so swings by hours between refreshes.
//!
//! The estimate is a pure function of UPower's rate history for the battery
//! (one record per 30 s refresh, kept by upowerd across restarts) and the
//! current reading, so the bar, the Control Center and Settings compute the
//! same value without sharing state. [`Shown`] adds the rounding and
//! hysteresis that keep the displayed number from flickering.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::i18n::tr;
use crate::tr;

/// UPower `Device.State` values.
pub const CHARGING: u32 = 1;
pub const DISCHARGING: u32 = 2;

/// History older than this has no say in the average.
const WINDOW: u64 = 30 * 60;
/// How far back the previous discharge is looked for, as the first estimate
/// after unplugging.
const PRIOR_SPAN: u64 = 6 * 3600;
/// Weight of a record decays with this time constant: the average follows a
/// sustained change in use within a few minutes, while a burst of one or two
/// refreshes moves it a little.
const DISCHARGE_TAU: f64 = 6.0 * 60.0;
/// Charging power changes faster as the charger tapers.
const CHARGE_TAU: f64 = 3.0 * 60.0;
/// A record stands for at most this long; a longer gap is a suspend or
/// upowerd restart, not a steady rate.
const MAX_HOLD: u64 = 90;
/// A gap this long restarts the confidence period, as after resume.
const RESUME_GAP: u64 = 10 * 60;
/// Seconds of the current session needed before a value is shown.
const SETTLE_WITH_PRIOR: u64 = 60;
const SETTLE: u64 = 3 * 60;
/// The previous discharge's average counts as this many seconds of samples
/// when the session starts, fading out over [`PRIOR_FADE`].
const PRIOR_WEIGHT: f64 = 5.0 * 60.0;
const PRIOR_FADE: f64 = 15.0 * 60.0;
/// Estimates longer than this are not believable and are hidden, as UPower
/// and Windows do.
const LONGEST: f64 = 20.0 * 3600.0;
/// A rate above this is a firmware glitch.
const MAX_RATE: f64 = 300.0;
/// Below this the charger is close to its termination current.
const MIN_RATE: f64 = 0.05;
/// Charge level where laptop chargers typically switch from constant current
/// to constant voltage and the power tapers.
const TAPER_START: f64 = 0.8;

/// One UPower history record: Unix time, value and `Device.State`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Record {
    pub time: u64,
    pub value: f64,
    pub state: u32,
}

/// The battery as UPower reports it now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub now: u64,
    pub state: u32,
    pub percent: f64,
    /// Energy and capacity in Wh; zero when the firmware reports charge only.
    pub energy: f64,
    pub energy_full: f64,
    /// Present power in W, positive while charging or discharging.
    pub rate: f64,
}

/// What can be said about the time remaining.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Estimate {
    /// Discharging or charging, but too recently to average.
    Calculating,
    /// Seconds until empty.
    Empty(u32),
    /// Seconds until full.
    Full(u32),
    /// Full, on AC without charging, or not believable.
    None,
}

/// The estimate for `reading` from the battery's `rate` history and, when
/// the firmware reports no power, its `charge` (percentage) history. Records
/// may come in any order.
#[must_use]
pub fn estimate(reading: &Reading, rate: &[Record], charge: &[Record]) -> Estimate {
    let charging = match reading.state {
        CHARGING => true,
        DISCHARGING => false,
        _ => return Estimate::None,
    };
    let mut rate: Vec<Record> = rate
        .iter()
        .copied()
        .filter(|r| r.time <= reading.now && r.time + PRIOR_SPAN >= reading.now)
        .collect();
    rate.sort_by_key(|r| r.time);
    // The current reading is the newest sample unless upowerd already
    // recorded it.
    if reading.rate > 0.0 && rate.last().is_none_or(|r| r.time + 15 < reading.now) {
        rate.push(Record {
            time: reading.now,
            value: reading.rate,
            state: reading.state,
        });
    }
    let start = session_start(&rate, reading.state);
    let session = &rate[start..];
    let settle_from = settle_start(session);
    let settled = reading.now.saturating_sub(settle_from);
    let power = if charging {
        average(session, reading.now, CHARGE_TAU)
    } else {
        average(session, reading.now, DISCHARGE_TAU)
    };
    let prior = (!charging)
        .then(|| previous_discharge(&rate[..start]))
        .flatten();
    let needed = if prior.is_some() {
        SETTLE_WITH_PRIOR
    } else {
        SETTLE
    };
    if settled < needed || session.len() < 2 {
        // The firmware reports no power at all: use the percentage slope.
        if power.is_none() && settled >= needed {
            return from_charge(reading, charge);
        }
        return Estimate::Calculating;
    }
    let Some(mut power) = power else {
        return from_charge(reading, charge);
    };
    if let Some(prior) = prior {
        let session_seconds = reading.now.saturating_sub(session[0].time) as f64;
        let weight = PRIOR_WEIGHT * (1.0 - session_seconds / PRIOR_FADE).max(0.0);
        let own = session_seconds.min(PRIOR_FADE);
        power = (power * own + prior * weight) / (own + weight);
    }
    if reading.energy <= 0.0 || reading.energy_full <= 0.0 {
        return from_charge(reading, charge);
    }
    let seconds = if charging {
        until_full(reading, power, &rate[start..])
    } else {
        Some(reading.energy / power * 3600.0)
    };
    finish(seconds, charging)
}

fn finish(seconds: Option<f64>, charging: bool) -> Estimate {
    match seconds {
        Some(s) if s.is_finite() && s > 0.0 && s <= LONGEST => {
            let s = s.round() as u32;
            if charging {
                Estimate::Full(s)
            } else {
                Estimate::Empty(s)
            }
        }
        _ => Estimate::None,
    }
}

// The index of the first record of the current charging or discharging run.
fn session_start(records: &[Record], state: u32) -> usize {
    records
        .iter()
        .rposition(|r| r.state != state)
        .map_or(0, |i| i + 1)
}

// When the confidence period began: the session start, or the last resume.
fn settle_start(session: &[Record]) -> u64 {
    let mut from = session.first().map_or(u64::MAX, |r| r.time);
    for pair in session.windows(2) {
        if pair[1].time - pair[0].time > RESUME_GAP {
            from = pair[1].time;
        }
    }
    from
}

// A time-weighted, exponentially decaying average of plausible rates in the
// window. Each rate is first replaced by the median of it and the four
// before it, so a burst of one or two refreshes (a page load, a wake-up)
// leaves the average alone while a sustained change passes a minute later.
fn average(session: &[Record], now: u64, tau: f64) -> Option<f64> {
    let plausible: Vec<(usize, &Record)> = session
        .iter()
        .enumerate()
        .filter(|(_, r)| (MIN_RATE..=MAX_RATE).contains(&r.value))
        .collect();
    let recent: Vec<(u64, u64, f64)> = plausible
        .iter()
        .enumerate()
        .filter(|(_, (_, r))| r.time + WINDOW >= now)
        .map(|(k, (i, r))| {
            let next = session.get(i + 1).map_or(now, |n| n.time);
            let hold = next.saturating_sub(r.time).clamp(1, MAX_HOLD);
            let filtered = median(
                plausible[k.saturating_sub(4)..=k]
                    .iter()
                    .map(|(_, r)| r.value),
            );
            (r.time, hold, filtered)
        })
        .collect();
    if recent.is_empty() {
        return None;
    }
    let (mut sum, mut weights) = (0.0, 0.0);
    for (time, hold, value) in recent {
        let age = now.saturating_sub(time) as f64;
        let weight = hold as f64 * (-age / tau).exp();
        sum += weight * value;
        weights += weight;
    }
    (weights > 0.0).then(|| sum / weights)
}

fn median(values: impl Iterator<Item = f64>) -> f64 {
    let mut values: Vec<f64> = values.collect();
    values.sort_by(f64::total_cmp);
    let mid = values.len() / 2;
    if values.len().is_multiple_of(2) {
        (values[mid - 1] + values[mid]) / 2.0
    } else {
        values[mid]
    }
}

// The plain mean of the most recent earlier discharge in the records, as
// the expectation for a new one.
fn previous_discharge(records: &[Record]) -> Option<f64> {
    let end = records.iter().rposition(|r| r.state == DISCHARGING)?;
    let start = records[..end]
        .iter()
        .rposition(|r| r.state != DISCHARGING)
        .map_or(0, |i| i + 1);
    let run = &records[start..=end];
    if run.len() < 10 {
        return None;
    }
    let plausible: Vec<f64> = run
        .iter()
        .map(|r| r.value)
        .filter(|v| (MIN_RATE..=MAX_RATE).contains(v))
        .collect();
    (!plausible.is_empty()).then(|| median(plausible.into_iter()))
}

// Time to full with a constant-current phase up to [`TAPER_START`] at the
// averaged power, then a constant-voltage phase whose power decays
// exponentially to the charger's termination level (about C/20).
fn until_full(reading: &Reading, power: f64, session: &[Record]) -> Option<f64> {
    let full = reading.energy_full;
    let cutoff = (full / 20.0).max(0.5);
    let level = (reading.energy / full).clamp(0.0, 1.0);
    let tapering = level >= TAPER_START || tapering(session, reading.now);
    if power <= cutoff * 1.05 {
        // Within the last few percent: the remaining energy at the cutoff.
        return Some(((full - reading.energy).max(0.0) / cutoff * 3600.0).min(30.0 * 60.0));
    }
    let tail = |energy: f64, from: f64| energy / (from - cutoff) * (from / cutoff).ln() * 3600.0;
    if tapering {
        Some(tail((full - reading.energy).max(0.0), power))
    } else {
        let constant = (TAPER_START * full - reading.energy).max(0.0) / power * 3600.0;
        Some(constant + tail((1.0 - TAPER_START) * full, power))
    }
}

// Whether charging power has fallen by more than a tenth over the last ten
// minutes, the start of constant-voltage charging.
fn tapering(session: &[Record], now: u64) -> bool {
    let mean = |from: u64, to: u64| {
        let values: Vec<f64> = session
            .iter()
            .filter(|r| r.time + from >= now && r.time + to < now && r.value > MIN_RATE)
            .map(|r| r.value)
            .collect();
        (values.len() >= 3).then(|| values.iter().sum::<f64>() / values.len() as f64)
    };
    match (mean(4 * 60, 0), mean(10 * 60, 6 * 60)) {
        (Some(recent), Some(earlier)) => recent < earlier * 0.9,
        _ => false,
    }
}

// The percentage slope over the session, for firmware without power or
// energy readings.
fn from_charge(reading: &Reading, charge: &[Record]) -> Estimate {
    let charging = reading.state == CHARGING;
    let mut records: Vec<Record> = charge
        .iter()
        .copied()
        .filter(|r| r.time <= reading.now && r.time + WINDOW >= reading.now)
        .collect();
    records.sort_by_key(|r| r.time);
    let start = session_start(&records, reading.state);
    let session = &records[start..];
    let (Some(first), Some(last)) = (session.first(), session.last()) else {
        return Estimate::Calculating;
    };
    let span = last.time.saturating_sub(first.time);
    let change = (last.value - first.value).abs();
    if span < 5 * 60 || change < 2.0 {
        return Estimate::Calculating;
    }
    let per_second = change / span as f64;
    let left = if charging {
        100.0 - reading.percent
    } else {
        reading.percent
    };
    finish(Some(left.max(0.0) / per_second), charging)
}

/// The value on screen: rounded to a step that grows with the duration and
/// changed only when the estimate moves well past it, so a steady estimate
/// changes once per step instead of flickering at a rounding boundary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    estimate: Option<Estimate>,
}

impl Shown {
    /// The value to show for a new `estimate`.
    pub fn update(&mut self, estimate: Estimate) -> Estimate {
        let shown = match (self.estimate, estimate) {
            (Some(Estimate::Empty(old)), Estimate::Empty(new)) => Estimate::Empty(settle(old, new)),
            (Some(Estimate::Full(old)), Estimate::Full(new)) => Estimate::Full(settle(old, new)),
            (_, Estimate::Empty(new)) => Estimate::Empty(round(new)),
            (_, Estimate::Full(new)) => Estimate::Full(round(new)),
            (_, other) => other,
        };
        self.estimate = Some(shown);
        shown
    }
}

fn step(seconds: u32) -> u32 {
    match seconds {
        0..3600 => 60,
        3600..36_000 => 5 * 60,
        _ => 30 * 60,
    }
}

fn round(seconds: u32) -> u32 {
    let step = step(seconds);
    // Never round a positive time down to nothing.
    (((seconds + step / 2) / step) * step).max(60)
}

fn settle(old: u32, new: u32) -> u32 {
    let rounded = round(new);
    let step = step(old.min(new));
    if old.abs_diff(new) * 4 <= step * 3 || rounded == old {
        old
    } else {
        rounded
    }
}

/// "2 h 15 min", "45 min" or "3 h".
#[must_use]
pub fn duration(seconds: u32) -> String {
    let minutes = (seconds + 30) / 60;
    match (minutes / 60, minutes % 60) {
        (0, m) => tr!("shell-min-3", "arg0" => format!("{:}", m.max(1))),
        (h, 0) => tr!("shell-battery-hours", "hours" => format!("{:}", h)),
        (h, m) => tr!("shell-h-min-2", "arg0" => format!("{:}", h), "arg1" => format!("{:}", m)),
    }
}

/// "About 2 h 15 min left", "45 min until full" or "Calculating…".
#[must_use]
pub fn describe(estimate: Estimate) -> Option<String> {
    match estimate {
        Estimate::Calculating => Some(tr("shell-battery-calculating").into()),
        Estimate::Empty(seconds) => {
            Some(tr!("shell-battery-time-left", "time" => duration(seconds)))
        }
        Estimate::Full(seconds) => {
            Some(tr!("shell-battery-time-until-full", "time" => duration(seconds)))
        }
        Estimate::None => None,
    }
}

/// How long one history read is reused: upowerd refreshes every 30 s.
const HISTORY_REUSE: Duration = Duration::from_secs(25);

struct Cache {
    /// The battery whose history is read; `Some(None)` when there is none.
    device: Option<Option<zbus::zvariant::OwnedObjectPath>>,
    history: Option<(Instant, u32, Vec<Record>, Vec<Record>)>,
    /// Readings kept in memory when upowerd keeps no history.
    samples: VecDeque<Record>,
    /// What this process last showed.
    shown: Shown,
}

static CACHE: Mutex<Cache> = Mutex::new(Cache {
    device: None,
    history: None,
    samples: VecDeque::new(),
    shown: Shown { estimate: None },
});

/// The estimate to show for `reading`, from UPower's history. Reads nothing
/// more while the battery is neither charging nor discharging, and at most
/// one history per refresh of upowerd otherwise.
pub(crate) async fn read(system: &zbus::Connection, reading: Reading) -> Estimate {
    let estimate = if matches!(reading.state, CHARGING | DISCHARGING) {
        raw(system, reading).await
    } else {
        Estimate::None
    };
    CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .shown
        .update(estimate)
}

async fn raw(system: &zbus::Connection, reading: Reading) -> Estimate {
    let cached = {
        let mut cache = CACHE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        remember(&mut cache.samples, &reading);
        match &cache.history {
            Some((at, state, rate, charge))
                if at.elapsed() < HISTORY_REUSE && *state == reading.state =>
            {
                Some((rate.clone(), charge.clone()))
            }
            _ => None,
        }
    };
    let (rate, charge) = match cached {
        Some(history) => history,
        None => {
            let (rate, charge) = history(system, reading.energy <= 0.0).await;
            let mut cache = CACHE
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let rate = if rate.is_empty() {
                cache.samples.iter().copied().collect()
            } else {
                rate
            };
            cache.history = Some((Instant::now(), reading.state, rate.clone(), charge.clone()));
            (rate, charge)
        }
    };
    estimate(&reading, &rate, &charge)
}

fn remember(samples: &mut VecDeque<Record>, reading: &Reading) {
    if samples.back().is_some_and(|r| r.time + 25 > reading.now) {
        return;
    }
    samples.push_back(Record {
        time: reading.now,
        value: reading.rate,
        state: reading.state,
    });
    while samples
        .front()
        .is_some_and(|r| r.time + PRIOR_SPAN < reading.now)
        || samples.len() > 800
    {
        samples.pop_front();
    }
}

async fn history(system: &zbus::Connection, charge: bool) -> (Vec<Record>, Vec<Record>) {
    let Some(device) = battery_device(system).await else {
        return (Vec::new(), Vec::new());
    };
    let Ok(proxy) = zbus::Proxy::new(
        system,
        "org.freedesktop.UPower",
        device,
        "org.freedesktop.UPower.Device",
    )
    .await
    else {
        return (Vec::new(), Vec::new());
    };
    let get = |kind: &'static str| {
        let proxy = &proxy;
        async move {
            let records: zbus::Result<Vec<(u32, f64, u32)>> = proxy
                .call("GetHistory", &(kind, PRIOR_SPAN as u32, 1000_u32))
                .await;
            records
                .map(|records| {
                    records
                        .into_iter()
                        .map(|(time, value, state)| Record {
                            time: u64::from(time),
                            value,
                            state,
                        })
                        .collect::<Vec<Record>>()
                })
                .unwrap_or_default()
        }
    };
    let rate = get("rate").await;
    // The percentage slope is needed only when the firmware reports no
    // energy, or no power.
    let charge = if charge || rate.iter().all(|r| r.value <= 0.0) {
        get("charge").await
    } else {
        Vec::new()
    };
    (rate, charge)
}

// The system's one internal battery; several batteries have no single
// history, so their in-memory samples of the display device are used.
async fn battery_device(system: &zbus::Connection) -> Option<zbus::zvariant::OwnedObjectPath> {
    let cached = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .device
        .clone();
    if let Some(device) = cached {
        return device;
    }
    let upower = zbus::Proxy::new(
        system,
        "org.freedesktop.UPower",
        "/org/freedesktop/UPower",
        "org.freedesktop.UPower",
    )
    .await
    .ok()?;
    let devices: Vec<zbus::zvariant::OwnedObjectPath> =
        upower.call("EnumerateDevices", &()).await.ok()?;
    let mut batteries = Vec::new();
    for device in devices {
        let proxy = zbus::Proxy::new(
            system,
            "org.freedesktop.UPower",
            device.clone(),
            "org.freedesktop.UPower.Device",
        )
        .await
        .ok()?;
        let (kind, supply, history) = tokio::join!(
            proxy.get_property::<u32>("Type"),
            proxy.get_property::<bool>("PowerSupply"),
            proxy.get_property::<bool>("HasHistory"),
        );
        if kind == Ok(2) && supply == Ok(true) {
            batteries.push((device, history.unwrap_or(false)));
        }
    }
    let device = match <[_; 1]>::try_from(batteries) {
        Ok([(device, true)]) => Some(device),
        _ => None,
    };
    CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .device = Some(device.clone());
    device
}

#[cfg(test)]
mod tests;
