use super::*;
use std::fmt::Write as _;

/// UPower's own history from the Surface Laptop on 2026-11-30: a morning
/// discharge, a tapering charge to full, and an evening discharge.
const SURFACE_HISTORY: &str = include_str!("surface-history.csv");

struct Row {
    time: u64,
    state: u32,
    rate: f64,
    energy: f64,
    upower: f64,
}

fn rows(text: &str) -> Vec<Row> {
    text.lines()
        .skip(1)
        .map(|line| {
            let f: Vec<&str> = line.split(',').collect();
            Row {
                time: f[0].parse().unwrap(),
                state: f[1].parse().unwrap(),
                rate: f[2].parse().unwrap(),
                energy: f[3].parse().unwrap(),
                upower: f[4].parse().unwrap(),
            }
        })
        .collect()
}

fn record(time: u64, value: f64, state: u32) -> Record {
    Record { time, value, state }
}

fn reading(now: u64, state: u32, energy: f64, rate: f64) -> Reading {
    Reading {
        now,
        state,
        percent: energy / 40.0 * 100.0,
        energy,
        energy_full: 40.0,
        rate,
    }
}

// Replays `rows` as the Shell sees them, returning (time, raw UPower
// seconds, shown estimate) at every record.
fn replay(rows: &[Row]) -> Vec<(u64, f64, Estimate)> {
    let history: Vec<Record> = rows
        .iter()
        .map(|r| record(r.time, r.rate, r.state))
        .collect();
    let mut shown = Shown::default();
    rows.iter()
        .enumerate()
        .map(|(i, r)| {
            let now = Reading {
                now: r.time,
                state: r.state,
                percent: r.energy / 37.29 * 100.0,
                energy: r.energy,
                energy_full: 37.29,
                rate: r.rate,
            };
            (
                r.time,
                r.upower,
                shown.update(estimate(&now, &history[..=i], &[])),
            )
        })
        .collect()
}

// How far the implied empty time (now + remaining) moves between
// consecutive refreshes, in minutes: under steady use a good estimate names
// the same moment at every reading.
fn jitter(points: &[(u64, f64)]) -> f64 {
    let moves: Vec<f64> = points
        .windows(2)
        .filter(|w| w[1].0 - w[0].0 < 100)
        .map(|w| ((w[1].0 as f64 + w[1].1) - (w[0].0 as f64 + w[0].1)).abs() / 60.0)
        .collect();
    moves.iter().sum::<f64>() / moves.len() as f64
}

#[test]
fn surface_discharge_is_steadier_than_upower() {
    let rows = rows(SURFACE_HISTORY);
    // The evening discharge: from unplugging until the end of the record.
    let start = rows.iter().rposition(|r| r.state != DISCHARGING).unwrap() + 1;
    let replayed = replay(&rows[start..]);
    let shown: Vec<(u64, f64)> = replayed
        .iter()
        .filter_map(|(t, _, e)| match e {
            Estimate::Empty(s) => Some((*t, f64::from(*s))),
            _ => None,
        })
        .collect();
    let raw: Vec<(u64, f64)> = replayed
        .iter()
        .filter(|(_, raw, _)| *raw > 0.0)
        .map(|(t, raw, _)| (*t, *raw))
        .collect();
    assert!(shown.len() > 400, "{}", shown.len());
    let (shown_jitter, raw_jitter) = (jitter(&shown), jitter(&raw));
    assert!(
        shown_jitter * 8.0 < raw_jitter,
        "shown {shown_jitter:.1} min, raw {raw_jitter:.1} min"
    );
    // The number on screen moves by more than two steps at once only while
    // it follows the start of the trace's 15 minutes of CPU load.
    let big_jumps = shown
        .windows(2)
        .filter(|w| (w[0].1 - w[1].1).abs() > 10.0 * 60.0)
        .count();
    assert!(big_jumps * 50 < shown.len(), "{big_jumps}");
}

#[test]
fn surface_load_is_followed() {
    let rows = rows(SURFACE_HISTORY);
    let start = rows.iter().rposition(|r| r.state != DISCHARGING).unwrap() + 1;
    let replayed = replay(&rows[start..]);
    // Two CPU-bound processes from 21:09 raised the draw from 3.7 W to 14 W.
    let load = rows[start..].iter().position(|r| r.rate > 12.0).unwrap();
    let (time, _, shown) = replayed[load + 20];
    let row = &rows[start + load + 20];
    assert!(row.rate > 12.0 && row.time - time == 0);
    let Estimate::Empty(seconds) = shown else {
        panic!("{shown:?}")
    };
    let at_load = row.energy / 14.4 * 3600.0;
    assert!(
        (f64::from(seconds) - at_load).abs() < at_load * 0.35,
        "{seconds} s shown, {at_load:.0} s at the load"
    );
}

#[test]
fn surface_charge_to_full_is_closer_than_upower() {
    let rows = rows(SURFACE_HISTORY);
    let start = rows.iter().position(|r| r.state == CHARGING).unwrap();
    let end = start
        + rows[start..]
            .iter()
            .position(|r| r.state != CHARGING)
            .unwrap();
    let full_at = rows[end].time as f64;
    let replayed = replay(&rows[..end]);
    let (mut ours, mut theirs, mut count) = (0.0, 0.0, 0.0);
    for (time, raw, shown) in &replayed[start..] {
        if let Estimate::Full(seconds) = shown {
            let actual = full_at - *time as f64;
            ours += (f64::from(*seconds) - actual).abs();
            theirs += (raw - actual).abs();
            count += 1.0;
        }
    }
    assert!(count > 50.0, "{count}");
    let (ours, theirs) = (ours / count / 60.0, theirs / count / 60.0);
    assert!(
        ours * 1.5 < theirs,
        "ours {ours:.1} min, UPower {theirs:.1} min"
    );
}

#[test]
fn calculates_after_unplugging() {
    let mut history = vec![record(0, 20.0, CHARGING)];
    history.extend((1..=20).map(|i| record(i * 30, 6.0, DISCHARGING)));
    // Without an earlier discharge, three minutes pass first.
    let at = |s: u64| {
        estimate(
            &reading(s, DISCHARGING, 30.0, 6.0),
            &history[..=(s / 30) as usize],
            &[],
        )
    };
    assert_eq!(at(150), Estimate::Calculating);
    assert_eq!(at(210), Estimate::Empty(5 * 3600));
}

#[test]
fn earlier_discharge_shortens_calculating() {
    let mut history: Vec<Record> = (0..40).map(|i| record(i * 30, 5.0, DISCHARGING)).collect();
    history.extend((40..60).map(|i| record(i * 30, 25.0, CHARGING)));
    history.push(record(1800, 9.0, DISCHARGING));
    history.push(record(1830, 7.0, DISCHARGING));
    history.push(record(1860, 7.0, DISCHARGING));
    let now = reading(1860, DISCHARGING, 35.0, 7.0);
    assert_eq!(estimate(&now, &history[40..], &[]), Estimate::Calculating);
    let Estimate::Empty(seconds) = estimate(&now, &history, &[]) else {
        panic!()
    };
    // Between the session's ~7.4 W and the earlier 5 W, nearer the earlier.
    let power = 35.0 / (f64::from(seconds) / 3600.0);
    assert!((5.0..7.0).contains(&power), "{power}");
}

#[test]
fn resume_restarts_calculating() {
    let mut history: Vec<Record> = (0..20).map(|i| record(i * 30, 5.0, DISCHARGING)).collect();
    history.push(record(4000, 5.0, DISCHARGING));
    history.push(record(4030, 5.0, DISCHARGING));
    let now = reading(4030, DISCHARGING, 30.0, 5.0);
    assert_eq!(estimate(&now, &history, &[]), Estimate::Calculating);
    history.extend((1..=6).map(|i| record(4030 + i * 30, 5.0, DISCHARGING)));
    let now = reading(4210, DISCHARGING, 30.0, 5.0);
    assert_eq!(estimate(&now, &history, &[]), Estimate::Empty(6 * 3600));
}

#[test]
fn a_burst_barely_moves_the_estimate() {
    let mut history: Vec<Record> = (0..40).map(|i| record(i * 30, 4.0, DISCHARGING)).collect();
    history.push(record(1200, 40.0, DISCHARGING));
    let now = reading(1200, DISCHARGING, 20.0, 40.0);
    let Estimate::Empty(seconds) = estimate(&now, &history, &[]) else {
        panic!()
    };
    // UPower would say 30 min; four hours is right for the steady 4 W.
    assert!(seconds > 4 * 3600 + 20 * 60, "{seconds}");
}

#[test]
fn sustained_load_is_followed_within_minutes() {
    let mut history: Vec<Record> = (0..40).map(|i| record(i * 30, 4.0, DISCHARGING)).collect();
    history.extend((40..60).map(|i| record(i * 30, 12.0, DISCHARGING)));
    let now = reading(1770, DISCHARGING, 24.0, 12.0);
    let Estimate::Empty(seconds) = estimate(&now, &history, &[]) else {
        panic!()
    };
    let power = 24.0 / (f64::from(seconds) / 3600.0);
    assert!((9.5..12.0).contains(&power), "{power}");
}

#[test]
fn percentage_slope_without_power() {
    let rate: Vec<Record> = (0..20).map(|i| record(i * 30, 0.0, DISCHARGING)).collect();
    let charge: Vec<Record> = (0..=10)
        .map(|i| record(i * 60, 80.0 - i as f64 * 0.5, DISCHARGING))
        .collect();
    let now = Reading {
        now: 600,
        state: DISCHARGING,
        percent: 75.0,
        energy: 0.0,
        energy_full: 0.0,
        rate: 0.0,
    };
    // 5 % in 10 min: 75 % lasts 150 min.
    assert_eq!(estimate(&now, &rate, &charge), Estimate::Empty(150 * 60));
}

#[test]
fn implausible_times_are_hidden() {
    let history: Vec<Record> = (0..20).map(|i| record(i * 30, 0.3, DISCHARGING)).collect();
    let now = reading(600, DISCHARGING, 39.0, 0.3);
    assert_eq!(estimate(&now, &history, &[]), Estimate::None);
    let now = reading(600, 4, 40.0, 0.0);
    assert_eq!(estimate(&now, &history, &[]), Estimate::None);
}

#[test]
fn charging_tapers_above_eighty_percent() {
    let history: Vec<Record> = (0..20).map(|i| record(i * 30, 30.0, CHARGING)).collect();
    let low = estimate(&reading(600, CHARGING, 20.0, 30.0), &history, &[]);
    let Estimate::Full(seconds) = low else {
        panic!()
    };
    // 12 Wh at 30 W is 24 min; the last 8 Wh take longer than 16 min.
    assert!((50 * 60..90 * 60).contains(&seconds), "{seconds}");
}

#[test]
fn rounding_steps_with_duration() {
    let mut shown = Shown::default();
    assert_eq!(
        shown.update(Estimate::Empty(44 * 60 + 20)),
        Estimate::Empty(44 * 60)
    );
    let mut shown = Shown::default();
    assert_eq!(shown.update(Estimate::Empty(8170)), Estimate::Empty(8100));
    let mut shown = Shown::default();
    assert_eq!(
        shown.update(Estimate::Empty(40_000)),
        Estimate::Empty(39_600)
    );
    assert_eq!(shown.update(Estimate::Empty(20)), Estimate::Empty(60));
}

#[test]
fn hysteresis_holds_near_a_boundary() {
    let mut shown = Shown::default();
    assert_eq!(shown.update(Estimate::Empty(8100)), Estimate::Empty(8100));
    // 2 h 17 min and 2 h 12 min stay at 2 h 15 min.
    assert_eq!(shown.update(Estimate::Empty(8220)), Estimate::Empty(8100));
    assert_eq!(shown.update(Estimate::Empty(7920)), Estimate::Empty(8100));
    // 2 h 10 min is past three quarters of a step.
    assert_eq!(shown.update(Estimate::Empty(7800)), Estimate::Empty(7800));
    assert_eq!(shown.update(Estimate::Calculating), Estimate::Calculating);
    assert_eq!(shown.update(Estimate::Full(1830)), Estimate::Full(1860));
}

#[test]
fn describes_each_state() {
    let describe = |e| describe(e).map(|s| s.replace(['\u{2068}', '\u{2069}'], ""));
    crate::i18n::canonical(|| {
        assert_eq!(
            describe(Estimate::Calculating).as_deref(),
            Some("Calculating…")
        );
        assert_eq!(
            describe(Estimate::Empty(8100)).as_deref(),
            Some("About 2 h 15 min left")
        );
        assert_eq!(
            describe(Estimate::Empty(7200)).as_deref(),
            Some("About 2 h left")
        );
        assert_eq!(
            describe(Estimate::Full(45 * 60)).as_deref(),
            Some("45 min until full")
        );
        assert_eq!(describe(Estimate::None), None);
    });
}

/// Writes the replayed traces for the report's chart:
/// `BATTERY_TRACE_OUT=dir cargo test … battery_estimate -- --ignored`.
#[test]
#[ignore = "writes report data"]
fn write_report_traces() {
    let Some(dir) = std::env::var_os("BATTERY_TRACE_OUT") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let mut traces = vec![("surface-history", SURFACE_HISTORY.to_owned())];
    if let Some(extra) = std::env::var_os("BATTERY_TRACE_EXTRA") {
        let path = std::path::PathBuf::from(extra);
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        traces.push((
            Box::leak(name.into_boxed_str()),
            std::fs::read_to_string(path).unwrap(),
        ));
    }
    for (name, text) in traces {
        let mut out = String::from("time,state,rate,energy,upower_seconds,shown_seconds,shown\n");
        for ((time, raw, shown), row) in replay(&rows(&text)).into_iter().zip(rows(&text)) {
            let (seconds, kind) = match shown {
                Estimate::Empty(s) => (s, "empty"),
                Estimate::Full(s) => (s, "full"),
                Estimate::Calculating => (0, "calculating"),
                Estimate::None => (0, "none"),
            };
            writeln!(
                out,
                "{time},{},{},{},{raw},{seconds},{kind}",
                row.state, row.rate, row.energy
            )
            .unwrap();
        }
        std::fs::write(dir.join(format!("{name}-replay.csv")), out).unwrap();
    }
    // The cost of one estimate over six hours of 30 s records.
    let rows = rows(SURFACE_HISTORY);
    let last = rows.iter().rposition(|r| r.state == DISCHARGING).unwrap();
    let history: Vec<Record> = rows[..=last]
        .iter()
        .map(|r| record(r.time, r.rate, r.state))
        .collect();
    let now = Reading {
        now: rows[last].time,
        state: DISCHARGING,
        percent: 60.0,
        energy: rows[last].energy,
        energy_full: 37.29,
        rate: rows[last].rate,
    };
    let started = std::time::Instant::now();
    for _ in 0..1000 {
        std::hint::black_box(estimate(std::hint::black_box(&now), &history, &[]));
    }
    std::fs::write(
        dir.join("estimate-cost.txt"),
        format!(
            "{} records, {:.1} us per estimate\n",
            history.len(),
            started.elapsed().as_secs_f64() * 1e3
        ),
    )
    .unwrap();
}
