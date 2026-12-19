//! Background activity metadata from enzimos-activityd.
//!
//! Only a job's originating window hides its work; window tags are scoped to the publisher PID.
//! Without a tag, any window of that PID counts as the origin. Metadata grants no launch
//! authority.

use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

pub const PROTOCOL_VERSION: u32 = 1;
const MAX_JOBS: usize = 64;
const MAX_LINE: usize = 256 * 1024;
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// Minimum elapsed time before a [`Visibility::WhenUnfocused`] job may appear in the Shell bar.
pub const MIN_REVEAL_ELAPSED: Duration = Duration::from_millis(2500);
/// Minimum estimated remaining time required at reveal for jobs with progress or ETA.
pub const MIN_REVEAL_REMAINING: Duration = Duration::from_millis(1500);
/// Maximum additional hold past [`MIN_REVEAL_ELAPSED`] before any still-unfinished job must show.
pub const MAX_REVEAL_HOLD: Duration = Duration::from_millis(5000);
/// Total elapsed time (`MIN_REVEAL_ELAPSED + MAX_REVEAL_HOLD`, 7.5 s) after which any
/// still-unfinished job reveals unconditionally regardless of ETA or progress.
pub const FORCE_REVEAL_ELAPSED: Duration = Duration::from_millis(7500);

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Running,
    Paused,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    Bytes,
    Items,
    Steps,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
    pub unit: Unit,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Succeeded,
    Failed,
    Cancelled,
}

/// Producer choice for the transient live activity surface.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    /// Suppress work while its originating window is active.
    #[default]
    WhenUnfocused,
    /// Show work even while its originating window is active.
    Always,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Work {
    #[serde(default)]
    pub visibility: Visibility,
    pub job: String,
    pub label: String,
    #[serde(default)]
    pub detail: String,
    pub state: State,
    #[serde(default)]
    pub progress: Option<Progress>,
    #[serde(default)]
    pub eta_ms: Option<u64>,
    #[serde(default)]
    pub window_token: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub id: String,
    pub app_id: String,
    pub peer_pid: u32,
    pub work: Work,
    pub outcome: Option<Outcome>,
    pub age_ms: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Frame {
    op: String,
    version: u32,
    generation: String,
    revision: u64,
    jobs: Vec<Job>,
}

/// The service's latest state, as received.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub generation: String,
    pub revision: u64,
    pub jobs: Vec<Job>,
    /// When it arrived; ages and estimates run from here.
    pub received: Instant,
}

fn plain(text: &str, max: usize) -> bool {
    text.len() <= max
        && !text.chars().any(|c| {
            c.is_control() || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn token(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 128
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:".contains(&b))
}

/// One snapshot line, checked against the v1 bounds. Anything else ends the
/// connection, as the protocol asks of a subscriber.
pub fn parse(line: &[u8]) -> Result<Snapshot, &'static str> {
    let frame: Frame = serde_json::from_slice(line).map_err(|_| tr("shell-not-a-snapshot"))?;
    if frame.op != "snapshot" || frame.version != PROTOCOL_VERSION {
        return Err(tr("shell-not-a-version-1-snapshot"));
    }
    if frame.jobs.len() > MAX_JOBS || !plain(&frame.generation, 128) {
        return Err(tr("shell-snapshot-out-of-bounds"));
    }
    for job in &frame.jobs {
        let work = &job.work;
        let valid = plain(&job.id, 128)
            && !job.app_id.is_empty()
            && job.app_id.len() <= 128
            && job.app_id.split('.').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            })
            && !work.label.trim().is_empty()
            && plain(&work.label, 96)
            && plain(&work.detail, 160)
            && work.window_token.as_deref().is_none_or(token)
            && work
                .progress
                .is_none_or(|p| p.total > 0 && p.done <= p.total)
            && work.eta_ms.is_none_or(|eta| eta <= 7 * 24 * 3600 * 1000)
            && (work.state != State::Paused || work.eta_ms.is_none());
        if !valid {
            return Err(tr("shell-job-out-of-bounds"));
        }
    }
    Ok(Snapshot {
        generation: frame.generation,
        revision: frame.revision,
        jobs: frame.jobs,
        received: Instant::now(),
    })
}

/// What the compositor reports about windows, for suppression.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Windows {
    /// The active window's owner and tag.
    pub active: Option<(u32, Option<String>)>,
    /// Every mapped window's owner and tag.
    pub tagged: Vec<(u32, String)>,
}

impl Windows {
    /// Whether `job` belongs to the active window: its verified tag, or with
    /// no verified tag, its process.
    #[must_use]
    pub fn is_origin(&self, job: &Job) -> bool {
        let Some((pid, tag)) = &self.active else {
            return false;
        };
        let verified = job.work.window_token.as_ref().filter(|token| {
            self.tagged
                .iter()
                .any(|(owner, tag)| *owner == job.peer_pid && tag == *token)
        });
        match verified {
            Some(token) => *pid == job.peer_pid && tag.as_deref() == Some(token.as_str()),
            None => *pid == job.peer_pid,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct SeenJob {
    first_seen: Instant,
    revealed: bool,
}

/// Central anti-noise reveal gate for the Shell bar.
///
/// [`Visibility::Always`] jobs (timers, dictation, active recording, OS jobs) reveal
/// immediately. [`Visibility::WhenUnfocused`] jobs — including third-party LauncherEntry
/// jobs — stay hidden until they have run for at least [`MIN_REVEAL_ELAPSED`] (2.5 s) and,
/// when progress or an ETA is present, have at least [`MIN_REVEAL_REMAINING`] (1.5 s)
/// estimated remaining. Once revealed, a job stays visible through its completion linger.
#[derive(Clone, Debug, Default)]
pub struct RevealGate {
    seen: HashMap<String, SeenJob>,
}

impl RevealGate {
    pub fn clear(&mut self) {
        self.seen.clear();
    }

    /// Synchronises tracked jobs with `snapshot` and latches any job eligible at `now`.
    pub fn sync(&mut self, snapshot: &Snapshot, now: Instant) -> bool {
        let live: HashSet<&str> = snapshot.jobs.iter().map(|job| job.id.as_str()).collect();
        self.seen.retain(|id, _| live.contains(id.as_str()));
        let mut newly_revealed = false;
        for job in &snapshot.jobs {
            let entry = self.seen.entry(job.id.clone()).or_insert(SeenJob {
                first_seen: now,
                revealed: job.work.visibility == Visibility::Always,
            });
            if !entry.revealed && Self::qualifies(job, entry.first_seen, snapshot.received, now) {
                entry.revealed = true;
                newly_revealed = true;
            }
        }
        newly_revealed
    }

    /// Re-evaluates unrevealed jobs at `now` (e.g. when a reveal timer fires).
    pub fn evaluate(&mut self, snapshot: &Snapshot, now: Instant) -> bool {
        let mut newly_revealed = false;
        for job in &snapshot.jobs {
            if let Some(entry) = self.seen.get_mut(&job.id)
                && !entry.revealed
                && Self::qualifies(job, entry.first_seen, snapshot.received, now)
            {
                entry.revealed = true;
                newly_revealed = true;
            }
        }
        newly_revealed
    }

    /// Whether `job` has passed the reveal gate and may be shown in the bar or dock.
    #[must_use]
    pub fn is_revealed(&self, job: &Job) -> bool {
        job.work.visibility == Visibility::Always
            || self.seen.get(&job.id).is_some_and(|entry| entry.revealed)
    }

    /// Earliest instant at which an unrevealed unfinished job should be re-evaluated:
    /// first at [`MIN_REVEAL_ELAPSED`] (2.5 s), and if still held by ETA/progress, again at
    /// [`FORCE_REVEAL_ELAPSED`] (7.5 s) so a stalled or finalizing job is never hidden forever.
    #[must_use]
    pub fn next_deadline(&self, snapshot: &Snapshot, now: Instant) -> Option<Instant> {
        snapshot
            .jobs
            .iter()
            .filter(|job| job.work.visibility == Visibility::WhenUnfocused && job.outcome.is_none())
            .filter_map(|job| self.seen.get(&job.id))
            .filter(|entry| !entry.revealed)
            .filter_map(|entry| {
                let first = entry.first_seen.checked_add(MIN_REVEAL_ELAPSED)?;
                if first > now {
                    return Some(first);
                }
                let force = entry.first_seen.checked_add(FORCE_REVEAL_ELAPSED)?;
                (force > now).then_some(force)
            })
            .min()
    }

    fn qualifies(job: &Job, first_seen: Instant, received: Instant, now: Instant) -> bool {
        if job.work.visibility == Visibility::Always {
            return true;
        }
        if job.outcome.is_some() {
            return false;
        }
        let elapsed = now.saturating_duration_since(first_seen);
        if elapsed < MIN_REVEAL_ELAPSED {
            return false;
        }
        // Any job still unfinished past the max hold must show regardless of ETA or progress
        // (covers progress jumps, stalled 100% finalizing, and underestimated/stale ETAs).
        if elapsed >= FORCE_REVEAL_ELAPSED {
            return true;
        }
        if let Some(eta_ms) = job.work.eta_ms {
            if job.work.state == State::Running {
                let since_update =
                    Duration::from_millis(job.age_ms) + now.saturating_duration_since(received);
                let remaining = Duration::from_millis(eta_ms).saturating_sub(since_update);
                return remaining >= MIN_REVEAL_REMAINING;
            }
            return true;
        }
        if let Some(progress) = job.work.progress {
            if progress.done >= progress.total {
                // Finalizing at 100%: hold past 2.5 s so instant completions stay quiet,
                // while FORCE_REVEAL_ELAPSED guarantees long finalization still reveals.
                return false;
            }
            if progress.done == 0 {
                return true;
            }
            let remaining_units = progress.total - progress.done;
            let remaining_secs =
                elapsed.as_secs_f64() * (remaining_units as f64 / progress.done as f64);
            return remaining_secs >= MIN_REVEAL_REMAINING.as_secs_f64();
        }
        true
    }
}

/// The work the bar shows, in a stable order: unfinished first, then by app
/// and service id.
#[must_use]
pub fn visible<'a>(snapshot: &'a Snapshot, windows: &Windows) -> Vec<&'a Job> {
    let mut jobs: Vec<&Job> = snapshot
        .jobs
        .iter()
        .filter(|job| job.work.visibility == Visibility::Always || !windows.is_origin(job))
        .collect();
    jobs.sort_by(|a, b| {
        (a.outcome.is_some(), &a.app_id, &a.id).cmp(&(b.outcome.is_some(), &b.app_id, &b.id))
    });
    jobs
}

/// Returns an outcome, pause state or remaining estimate; elapsed estimates never imply
/// completion.
#[must_use]
pub fn status(job: &Job, received: Instant, now: Instant) -> Option<String> {
    if let Some(outcome) = job.outcome {
        return Some(
            match outcome {
                Outcome::Succeeded => tr("shell-done"),
                Outcome::Failed => tr("shell-failed"),
                Outcome::Cancelled => tr("shell-cancelled"),
            }
            .into(),
        );
    }
    if job.work.state == State::Paused {
        return Some(tr("shell-paused").into());
    }
    let eta = Duration::from_millis(job.work.eta_ms?);
    let elapsed = Duration::from_millis(job.age_ms) + now.saturating_duration_since(received);
    let left = eta.checked_sub(elapsed).filter(|left| !left.is_zero())?;
    let seconds = left.as_secs().max(1);
    Some(if seconds < 60 {
        tr!("shell-about-s-left", "arg0" => format!("{:}", seconds))
    } else if seconds < 3600 {
        tr!("shell-about-min-left", "arg0" => format!("{:}", seconds.div_ceil(60)))
    } else {
        tr!("shell-about-h-left", "arg0" => format!("{:}", seconds.div_ceil(3600)))
    })
}

/// Completed fraction, or `None` for work of unknown size.
#[must_use]
pub fn fraction(job: &Job) -> Option<f32> {
    job.work
        .progress
        .map(|p| (p.done as f64 / p.total as f64) as f32)
}

/// Whether the bar needs a clock to count an estimate down.
#[must_use]
pub fn counting(jobs: &[&Job]) -> bool {
    jobs.iter().any(|job| {
        job.outcome.is_none() && job.work.state == State::Running && job.work.eta_ms.is_some()
    })
}

#[derive(Clone, Debug)]
pub enum Event {
    Snapshot(Box<Snapshot>),
    /// Disconnected, or the service is absent: nothing is known.
    Cleared,
}

/// The service socket for this login, chosen as the framework's publisher
/// chooses it, so apps and the bar meet at one socket.
#[must_use]
pub fn socket() -> Option<std::path::PathBuf> {
    choose_socket(
        std::env::var_os("ENZUI_ACTIVITY_SOCKET"),
        std::env::var_os("XDG_RUNTIME_DIR"),
        std::path::Path::exists,
    )
}

// Legacy activity sockets remain a fallback only when the neutral service socket is absent.
fn choose_socket(
    explicit: Option<std::ffi::OsString>,
    runtime: Option<std::ffi::OsString>,
    exists: impl Fn(&std::path::Path) -> bool,
) -> Option<std::path::PathBuf> {
    if let Some(socket) = explicit
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return Some(socket);
    }
    let runtime = runtime
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())?;
    let neutral = runtime.join("enzui-activity/service.sock");
    let legacy = runtime.join("enzimos-activity/service.sock");
    Some(if !exists(&neutral) && exists(&legacy) {
        legacy
    } else {
        neutral
    })
}

/// Latest snapshots from the service, reconnecting with capped backoff.
pub fn subscription(socket: std::path::PathBuf) -> iced::Subscription<Event> {
    iced::Subscription::run_with(socket, stream)
}

// Subscription::run_with borrows its hashed data; the stream must not retain that borrow.
#[allow(
    clippy::ptr_arg,
    reason = "Subscription::run_with requires the concrete hashed data type."
)]
fn stream(socket: &std::path::PathBuf) -> impl iced::futures::Stream<Item = Event> + use<> {
    use iced::futures::SinkExt;
    let socket = socket.clone();
    iced::stream::channel(4, async move |mut output| {
        let mut backoff = Duration::from_millis(500);
        loop {
            let mut received = false;
            if let Ok(stream) = connect(&socket).await {
                let result = follow(stream, &mut output, &mut received).await;
                if result.is_err() && output.is_closed() {
                    return;
                }
            }
            if output.send(Event::Cleared).await.is_err() {
                return;
            }
            backoff = if received {
                Duration::from_millis(500)
            } else {
                (backoff * 2).min(MAX_BACKOFF)
            };
            tokio::time::sleep(backoff).await;
        }
    })
}

async fn connect(socket: &std::path::Path) -> std::io::Result<tokio::net::UnixStream> {
    use std::os::unix::fs::MetadataExt;
    use tokio::io::AsyncWriteExt;
    let mut stream = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::net::UnixStream::connect(socket),
    )
    .await??;
    let uid = std::fs::metadata("/proc/self")?.uid();
    if stream.peer_cred()?.uid() != uid {
        return Err(std::io::Error::other(tr(
            "shell-the-activity-service-belongs-to-another-user",
        )));
    }
    stream
        .write_all(format!("{{\"op\":\"subscribe\",\"version\":{PROTOCOL_VERSION}}}\n").as_bytes())
        .await?;
    Ok(stream)
}

async fn follow(
    stream: tokio::net::UnixStream,
    output: &mut iced::futures::channel::mpsc::Sender<Event>,
    received: &mut bool,
) -> Result<(), ()> {
    use iced::futures::SinkExt;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt};
    let mut reader = tokio::io::BufReader::new(stream);
    let mut generation: Option<String> = None;
    loop {
        let mut line = Vec::new();
        let read = (&mut reader)
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut line)
            .await
            .map_err(|_| ())?;
        if read == 0 || line.len() > MAX_LINE || line.last() != Some(&b'\n') {
            return Ok(());
        }
        let snapshot = parse(&line[..line.len() - 1]).map_err(|_| ())?;
        // A restarted service is a new generation: its ids start over.
        if generation
            .as_ref()
            .is_some_and(|g| *g != snapshot.generation)
            && output.send(Event::Cleared).await.is_err()
        {
            return Err(());
        }
        generation = Some(snapshot.generation.clone());
        *received = true;
        output
            .send(Event::Snapshot(Box::new(snapshot)))
            .await
            .map_err(|_| ())?;
    }
}

#[cfg(test)]
mod reveal_gate_tests {
    use super::*;

    fn snapshot_at(jobs: Vec<Job>, at: Instant) -> Snapshot {
        Snapshot {
            generation: "gen-1".into(),
            revision: 1,
            jobs,
            received: at,
        }
    }

    fn job(
        id: &str,
        app_id: &str,
        visibility: Visibility,
        progress: Option<Progress>,
        eta_ms: Option<u64>,
        outcome: Option<Outcome>,
    ) -> Job {
        Job {
            id: id.into(),
            app_id: app_id.into(),
            peer_pid: 42,
            work: Work {
                visibility,
                job: id.into(),
                label: "Work".into(),
                detail: String::new(),
                state: State::Running,
                progress,
                eta_ms,
                window_token: None,
            },
            outcome,
            age_ms: 0,
        }
    }

    #[test]
    fn short_1200ms_job_never_shows() {
        let t0 = Instant::now();
        let mut gate = RevealGate::default();
        let running = job(
            "1:copy-short",
            "dev.enzim.Files",
            Visibility::WhenUnfocused,
            Some(Progress {
                done: 1,
                total: 10,
                unit: Unit::Items,
            }),
            None,
            None,
        );
        let snap0 = snapshot_at(vec![running.clone()], t0);
        gate.sync(&snap0, t0);
        assert!(!gate.is_revealed(&snap0.jobs[0]));
        assert_eq!(gate.next_deadline(&snap0, t0), Some(t0 + MIN_REVEAL_ELAPSED));

        let t_mid = t0 + Duration::from_millis(800);
        let mid = job(
            "1:copy-short",
            "dev.enzim.Files",
            Visibility::WhenUnfocused,
            Some(Progress {
                done: 7,
                total: 10,
                unit: Unit::Items,
            }),
            None,
            None,
        );
        let snap_mid = snapshot_at(vec![mid], t_mid);
        gate.sync(&snap_mid, t_mid);
        assert!(!gate.is_revealed(&snap_mid.jobs[0]));

        let t_end = t0 + Duration::from_millis(1200);
        let finished = job(
            "1:copy-short",
            "dev.enzim.Files",
            Visibility::WhenUnfocused,
            Some(Progress {
                done: 10,
                total: 10,
                unit: Unit::Items,
            }),
            None,
            Some(Outcome::Succeeded),
        );
        let snap_end = snapshot_at(vec![finished], t_end);
        gate.sync(&snap_end, t_end);
        assert!(
            !gate.is_revealed(&snap_end.jobs[0]),
            "a 1.2 s job must never reveal, including on completion"
        );
    }

    #[test]
    fn small_photo_import_never_shows() {
        let t0 = Instant::now();
        let mut gate = RevealGate::default();
        // 4-photo import: at 2.5 s, 3 of 4 photos are done -> ~0.83 s remaining (< 1.5 s).
        let snap0 = snapshot_at(
            vec![job(
                "2:import-small",
                "dev.enzim.Photos",
                Visibility::WhenUnfocused,
                Some(Progress {
                    done: 0,
                    total: 4,
                    unit: Unit::Items,
                }),
                None,
                None,
            )],
            t0,
        );
        gate.sync(&snap0, t0);
        assert!(!gate.is_revealed(&snap0.jobs[0]));

        let t_2500 = t0 + MIN_REVEAL_ELAPSED;
        let snap_2500 = snapshot_at(
            vec![job(
                "2:import-small",
                "dev.enzim.Photos",
                Visibility::WhenUnfocused,
                Some(Progress {
                    done: 3,
                    total: 4,
                    unit: Unit::Items,
                }),
                None,
                None,
            )],
            t_2500,
        );
        gate.sync(&snap_2500, t_2500);
        assert!(
            !gate.is_revealed(&snap_2500.jobs[0]),
            "a 4-photo import nearly finished at 2.5 s must stay hidden"
        );

        let t_done = t0 + Duration::from_millis(3300);
        let snap_done = snapshot_at(
            vec![job(
                "2:import-small",
                "dev.enzim.Photos",
                Visibility::WhenUnfocused,
                Some(Progress {
                    done: 4,
                    total: 4,
                    unit: Unit::Items,
                }),
                None,
                Some(Outcome::Succeeded),
            )],
            t_done,
        );
        gate.sync(&snap_done, t_done);
        assert!(!gate.is_revealed(&snap_done.jobs[0]));
    }

    #[test]
    fn ten_second_copy_shows_after_2500ms() {
        let t0 = Instant::now();
        let mut gate = RevealGate::default();
        let snap0 = snapshot_at(
            vec![job(
                "3:copy-10s",
                "dev.enzim.Files",
                Visibility::WhenUnfocused,
                Some(Progress {
                    done: 0,
                    total: 100,
                    unit: Unit::Bytes,
                }),
                None,
                None,
            )],
            t0,
        );
        gate.sync(&snap0, t0);
        assert!(!gate.is_revealed(&snap0.jobs[0]));

        let t_2400 = t0 + Duration::from_millis(2400);
        let snap_2400 = snapshot_at(
            vec![job(
                "3:copy-10s",
                "dev.enzim.Files",
                Visibility::WhenUnfocused,
                Some(Progress {
                    done: 24,
                    total: 100,
                    unit: Unit::Bytes,
                }),
                None,
                None,
            )],
            t_2400,
        );
        gate.sync(&snap_2400, t_2400);
        assert!(!gate.is_revealed(&snap_2400.jobs[0]));

        // At 2.5 s, 25% is done -> 7.5 s estimated remaining (>= 1.5 s) -> reveals.
        let t_2500 = t0 + MIN_REVEAL_ELAPSED;
        let snap_2500 = snapshot_at(
            vec![job(
                "3:copy-10s",
                "dev.enzim.Files",
                Visibility::WhenUnfocused,
                Some(Progress {
                    done: 25,
                    total: 100,
                    unit: Unit::Bytes,
                }),
                None,
                None,
            )],
            t_2500,
        );
        assert!(gate.sync(&snap_2500, t_2500));
        assert!(gate.is_revealed(&snap_2500.jobs[0]));

        // Once revealed, stays visible near completion and during completion linger.
        let t_9500 = t0 + Duration::from_millis(9500);
        let snap_9500 = snapshot_at(
            vec![job(
                "3:copy-10s",
                "dev.enzim.Files",
                Visibility::WhenUnfocused,
                Some(Progress {
                    done: 95,
                    total: 100,
                    unit: Unit::Bytes,
                }),
                None,
                None,
            )],
            t_9500,
        );
        gate.sync(&snap_9500, t_9500);
        assert!(gate.is_revealed(&snap_9500.jobs[0]));

        let t_done = t0 + Duration::from_secs(10);
        let snap_done = snapshot_at(
            vec![job(
                "3:copy-10s",
                "dev.enzim.Files",
                Visibility::WhenUnfocused,
                Some(Progress {
                    done: 100,
                    total: 100,
                    unit: Unit::Bytes,
                }),
                None,
                Some(Outcome::Succeeded),
            )],
            t_done,
        );
        gate.sync(&snap_done, t_done);
        assert!(gate.is_revealed(&snap_done.jobs[0]));
    }

    #[test]
    fn visibility_always_and_eta_gate_behave_as_specified() {
        let t0 = Instant::now();
        let mut gate = RevealGate::default();
        let timer = job(
            "4:timer",
            "dev.enzim.Clock",
            Visibility::Always,
            None,
            Some(60_000),
            None,
        );
        let short_eta = job(
            "5:short-eta",
            "org.mozilla.firefox",
            Visibility::WhenUnfocused,
            None,
            Some(3500),
            None,
        );
        let snap0 = snapshot_at(vec![timer, short_eta], t0);
        gate.sync(&snap0, t0);
        assert!(
            gate.is_revealed(&snap0.jobs[0]),
            "Visibility::Always must show immediately"
        );
        assert!(!gate.is_revealed(&snap0.jobs[1]));

        // At 2.5 s, short_eta has only 1.0 s left (< 1.5 s) -> stays hidden,
        // and next_deadline schedules the FORCE_REVEAL_ELAPSED fallback timer.
        let t_2500 = t0 + MIN_REVEAL_ELAPSED;
        assert!(!gate.evaluate(&snap0, t_2500));
        assert!(!gate.is_revealed(&snap0.jobs[1]));
        assert_eq!(
            gate.next_deadline(&snap0, t_2500),
            Some(t0 + FORCE_REVEAL_ELAPSED)
        );
    }

    #[test]
    fn progress_jump_then_stall_reveals_at_max_hold() {
        let t0 = Instant::now();
        let mut gate = RevealGate::default();
        // 9 of 10 items done quickly, then 10th item stalls with no new snapshots.
        let snap = snapshot_at(
            vec![job(
                "6:jump-stall",
                "dev.enzim.Photos",
                Visibility::WhenUnfocused,
                Some(Progress {
                    done: 9,
                    total: 10,
                    unit: Unit::Items,
                }),
                None,
                None,
            )],
            t0,
        );
        gate.sync(&snap, t0);
        let t_2500 = t0 + MIN_REVEAL_ELAPSED;
        assert!(!gate.evaluate(&snap, t_2500));
        assert!(!gate.is_revealed(&snap.jobs[0]));
        assert_eq!(
            gate.next_deadline(&snap, t_2500),
            Some(t0 + FORCE_REVEAL_ELAPSED)
        );

        let t_force = t0 + FORCE_REVEAL_ELAPSED;
        assert!(gate.evaluate(&snap, t_force));
        assert!(gate.is_revealed(&snap.jobs[0]));
        assert_eq!(gate.next_deadline(&snap, t_force), None);
    }

    #[test]
    fn done_equals_total_while_finalizing_reveals_at_max_hold() {
        let t0 = Instant::now();
        let mut gate = RevealGate::default();
        let snap = snapshot_at(
            vec![job(
                "7:finalizing",
                "dev.enzim.Files",
                Visibility::WhenUnfocused,
                Some(Progress {
                    done: 100,
                    total: 100,
                    unit: Unit::Bytes,
                }),
                None,
                None,
            )],
            t0,
        );
        gate.sync(&snap, t0);
        let t_2500 = t0 + MIN_REVEAL_ELAPSED;
        assert!(!gate.evaluate(&snap, t_2500));
        assert_eq!(
            gate.next_deadline(&snap, t_2500),
            Some(t0 + FORCE_REVEAL_ELAPSED)
        );

        let t_force = t0 + FORCE_REVEAL_ELAPSED;
        assert!(gate.evaluate(&snap, t_force));
        assert!(gate.is_revealed(&snap.jobs[0]));
    }

    #[test]
    fn underestimated_or_stalled_eta_reveals_at_max_hold() {
        let t0 = Instant::now();
        let mut gate = RevealGate::default();
        let snap = snapshot_at(
            vec![job(
                "8:stalled-eta",
                "org.mozilla.firefox",
                Visibility::WhenUnfocused,
                None,
                Some(3000),
                None,
            )],
            t0,
        );
        gate.sync(&snap, t0);
        let t_2500 = t0 + MIN_REVEAL_ELAPSED;
        assert!(!gate.evaluate(&snap, t_2500));
        assert_eq!(
            gate.next_deadline(&snap, t_2500),
            Some(t0 + FORCE_REVEAL_ELAPSED)
        );

        let t_force = t0 + FORCE_REVEAL_ELAPSED;
        assert!(gate.evaluate(&snap, t_force));
        assert!(gate.is_revealed(&snap.jobs[0]));
    }
}
