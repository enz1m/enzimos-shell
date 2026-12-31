//! Background AI device calibration and the AI component install in the Shell
//! bar's active-processes indicator.
use crate::activity::fit;
use crate::ai_components::Setup;
use crate::i18n::tr;
use enzui_activity::{Error, Job, Outcome, Progress, Publisher, Status, Unit, Visibility};
use serde_json::Value;
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};

const IDLE: Duration = Duration::from_secs(10);
const RUNNING: Duration = Duration::from_secs(2);
const IO_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_TRANSIENT_MISSES: u8 = 3;
/// Polls to wait for the component backend before a finished install whose
/// result it cannot tell is cleared from the bar.
const MAX_UNKNOWN_RESULTS: u8 = 3;
/// How long a finished job waits for the bar to take and show its outcome.
const SHOW_LIMIT: Duration = Duration::from_secs(15);

/// Active calibration progress reported by `enzimos-inference` `/status`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub step: u64,
    pub total: u64,
    /// The service's number for this test, when it gives one.
    pub run: Option<u64>,
}

impl Running {
    pub fn from_status(status: &Value) -> Option<Self> {
        let cal = status.get("calibration").filter(|v| v.is_object())?;
        let total = cal["total"].as_u64().filter(|&n| n > 0)?;
        let step = cal["step"].as_u64().unwrap_or(0).min(total);
        let run = cal["run"].as_u64();
        Some(Self { step, total, run })
    }

    /// How this test ended, when the service recorded it for this run. A test
    /// can also stop because it was preempted or failed, so its progress
    /// disappearing says nothing on its own.
    fn outcome(&self, status: &Value) -> Option<Outcome> {
        let last = status.get("calibration_last")?;
        if self.run.is_none() || last["run"].as_u64() != self.run {
            return None;
        }
        match last["outcome"].as_str()? {
            "succeeded" => Some(Outcome::Succeeded),
            "failed" => Some(Outcome::Failed),
            "cancelled" => Some(Outcome::Cancelled),
            _ => None,
        }
    }

    pub fn status(&self) -> Status {
        Status {
            progress: Some(Progress {
                done: self.step,
                total: self.total,
                unit: Unit::Steps,
            }),
            ..Status::running(tr("shell-ai-calibration-activity"))
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Reading {
    Disabled,
    Unavailable,
    Status(Value),
}

#[derive(Debug, PartialEq, Eq)]
enum Action {
    None,
    Start(Running),
    Update(Running),
    Finish(Outcome),
    /// Remove the row without an outcome: how the test ended is unknown.
    Clear,
    /// Another test began between two polls: end the shown one's row, with
    /// its outcome when known, and start a row for the new one.
    Restart(Option<Outcome>, Running),
}

#[derive(Default)]
struct State {
    shown: Option<Running>,
    pending_start: bool,
    misses: u8,
}

impl State {
    fn active(&self) -> bool {
        self.shown.is_some() || self.pending_start
    }

    fn confirm_started(&mut self, running: Running) {
        self.shown = Some(running);
        self.pending_start = false;
    }

    fn step(&mut self, reading: Reading) -> Action {
        match reading {
            Reading::Disabled => {
                self.misses = 0;
                self.pending_start = false;
                if self.shown.take().is_some() {
                    Action::Finish(Outcome::Cancelled)
                } else {
                    Action::None
                }
            }
            Reading::Unavailable => {
                if self.shown.is_some() {
                    self.misses = self.misses.saturating_add(1);
                    if self.misses > MAX_TRANSIENT_MISSES {
                        self.misses = 0;
                        self.shown = None;
                        self.pending_start = false;
                        return Action::Clear;
                    }
                } else {
                    self.pending_start = false;
                }
                Action::None
            }
            Reading::Status(status) => {
                self.misses = 0;
                match (Running::from_status(&status), self.shown.as_ref()) {
                    (Some(running), Some(prev))
                        if running.run.is_some()
                            && prev.run.is_some()
                            && running.run != prev.run =>
                    {
                        let ended = prev.outcome(&status);
                        self.shown = None;
                        self.pending_start = true;
                        Action::Restart(ended, running)
                    }
                    (Some(running), Some(prev)) => {
                        self.pending_start = false;
                        if prev != &running {
                            self.shown = Some(running.clone());
                            Action::Update(running)
                        } else {
                            Action::None
                        }
                    }
                    (Some(running), None) => {
                        // Do not mark `shown` until publication succeeds so a
                        // failed start is retried on the next active poll.
                        self.pending_start = true;
                        Action::Start(running)
                    }
                    (None, Some(prev)) => {
                        let action = prev.outcome(&status).map_or(Action::Clear, Action::Finish);
                        self.shown = None;
                        self.pending_start = false;
                        action
                    }
                    (None, None) => {
                        self.pending_start = false;
                        Action::None
                    }
                }
            }
        }
    }
}

struct Tracker {
    publisher: Option<Publisher>,
    job: Option<Job>,
    state: State,
    /// The AI component install's job while it runs.
    setup: Option<Job>,
}

/// What the component install's indicator should do.
#[derive(Debug, PartialEq, Eq)]
enum SetupAction {
    None,
    Start,
    Finish(Outcome),
    /// Remove the row without an outcome.
    Clear,
}

/// A unit that ended cleanly can still have recorded a failed install, so a
/// success counts only once the backend confirms it. While the backend cannot
/// be read the row waits a few polls, then goes without claiming either.
fn confirmed_success(failed: Option<bool>, unknown: &mut u8) -> SetupAction {
    match failed {
        Some(true) => SetupAction::Finish(Outcome::Failed),
        Some(false) => SetupAction::Finish(Outcome::Succeeded),
        None if *unknown < MAX_UNKNOWN_RESULTS => {
            *unknown += 1;
            SetupAction::None
        }
        None => SetupAction::Clear,
    }
}

/// Finishes `job`, named by `failed` when it failed, and, off the poll loop,
/// keeps the outcome until the bar has taken it, even across a broker restart.
fn finish(job: Job, outcome: Outcome, failed: &'static str) {
    if outcome == Outcome::Failed {
        let _ = job.update(Status {
            detail: fit(tr("shell-live-failed-generic"), 160),
            ..Status::running(fit(tr(failed), 96))
        });
    }
    std::thread::spawn(move || {
        let _ = job.finish_and_wait(outcome, SHOW_LIMIT);
    });
}

/// An unknown reading keeps the indicator as it is; only a confirmed end
/// finishes it.
fn setup_action(reading: Setup, shown: bool) -> SetupAction {
    match (reading, shown) {
        (Setup::Running, false) => SetupAction::Start,
        (Setup::Succeeded, true) => SetupAction::Finish(Outcome::Succeeded),
        (Setup::Failed, true) => SetupAction::Finish(Outcome::Failed),
        _ => SetupAction::None,
    }
}

impl Tracker {
    fn apply_setup(&mut self, action: SetupAction) {
        match action {
            SetupAction::None => {}
            SetupAction::Start => {
                if self.publisher.is_none() {
                    self.publisher = Publisher::new("dev.enzim.Settings").ok();
                }
                self.setup = self.start(Status::running(tr("shell-ai-setup-activity")));
            }
            SetupAction::Finish(outcome) => {
                if let Some(job) = self.setup.take() {
                    finish(job, outcome, "shell-ai-acceleration-failed");
                }
            }
            SetupAction::Clear => self.setup = None,
        }
    }

    /// Publishes a new job. Only a publisher that has shut down is replaced:
    /// it may still be delivering an earlier job's outcome otherwise.
    fn start(&mut self, status: Status) -> Option<Job> {
        if self.publisher.is_none() {
            self.publisher = Publisher::new("dev.enzim.Settings").ok();
        }
        // The speed test counts its steps; the component install has none.
        let symbol = if status.progress.is_some() {
            "gauge"
        } else {
            "cpu"
        };
        match self
            .publisher
            .as_ref()?
            .start_with_visibility(status, Visibility::Always)
        {
            Ok(job) => {
                let _ = job.set_symbol(Some(symbol));
                Some(job)
            }
            Err(Error::Closed) => {
                self.publisher = None;
                None
            }
            Err(_) => None,
        }
    }

    fn start_calibration(&mut self, running: Running) {
        self.job = self.start(running.status());
        if self.job.is_some() {
            self.state.confirm_started(running);
        }
    }

    fn apply(&mut self, reading: Reading) {
        match self.state.step(reading) {
            Action::None => {}
            Action::Start(running) => self.start_calibration(running),
            Action::Restart(ended, running) => {
                if let Some(job) = self.job.take()
                    && let Some(outcome) = ended
                {
                    finish(job, outcome, "shell-ai-calibration-failed");
                }
                self.start_calibration(running);
            }
            Action::Update(running) => {
                if let Some(job) = &self.job {
                    let _ = job.update(running.status());
                }
            }
            Action::Finish(outcome) => {
                if let Some(job) = self.job.take() {
                    finish(job, outcome, "shell-ai-calibration-failed");
                }
            }
            Action::Clear => self.job = None,
        }
    }
}

fn inference_socket() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(PathBuf::from(runtime).join("enzimos-inference/service.sock"))
}

fn parse_http_status_json(raw: &[u8]) -> Reading {
    let Some(split) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Reading::Unavailable;
    };
    let head = &raw[..split];
    let status_line_end = head
        .windows(2)
        .position(|w| w == b"\r\n")
        .unwrap_or(head.len());
    let Ok(status_line) = std::str::from_utf8(&head[..status_line_end]) else {
        return Reading::Unavailable;
    };
    let mut parts = status_line.split_whitespace();
    let Some(proto) = parts.next() else {
        return Reading::Unavailable;
    };
    let Some(code) = parts.next() else {
        return Reading::Unavailable;
    };
    if !proto.starts_with("HTTP/") || code != "200" {
        return Reading::Unavailable;
    }
    match serde_json::from_slice(&raw[split + 4..]) {
        Ok(value) => Reading::Status(value),
        Err(_) => Reading::Unavailable,
    }
}

fn read_status() -> Reading {
    if !crate::local_ai::enabled() {
        return Reading::Disabled;
    }
    let Some(path) = inference_socket() else {
        return Reading::Unavailable;
    };
    if !path.exists() {
        return Reading::Unavailable;
    }
    let Ok(mut stream) = UnixStream::connect(&path) else {
        return Reading::Unavailable;
    };
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    if stream
        .write_all(b"GET /status HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .is_err()
    {
        return Reading::Unavailable;
    }
    let mut raw = Vec::new();
    if stream.take(65536).read_to_end(&mut raw).is_err() {
        return Reading::Unavailable;
    }
    parse_http_status_json(&raw)
}

/// The running speed test, if any; blocks briefly on the AI service.
#[must_use]
pub fn current() -> Option<Running> {
    match read_status() {
        Reading::Status(status) => Running::from_status(&status),
        Reading::Disabled | Reading::Unavailable => None,
    }
}

/// Follows background AI calibration for the whole session; it never yields.
pub fn subscription() -> iced::Subscription<()> {
    iced::Subscription::run(|| iced::futures::stream::once(follow()))
}

async fn follow() {
    let mut tracker = Tracker {
        publisher: None,
        job: None,
        state: State::default(),
        setup: None,
    };
    let mut system = None;
    let mut unknown = 0;
    loop {
        if system.is_none() {
            system = zbus::Connection::system().await.ok();
        }
        let setup = match &system {
            Some(system) => crate::ai_components::hardware_setup(system).await,
            None => Setup::Unknown,
        };
        let action = match setup_action(setup, tracker.setup.is_some()) {
            SetupAction::Finish(Outcome::Succeeded) => {
                confirmed_success(crate::ai_components::automatic_failed().await, &mut unknown)
            }
            action => action,
        };
        if action != SetupAction::None {
            unknown = 0;
        }
        tracker.apply_setup(action);
        let reading = tokio::task::spawn_blocking(read_status)
            .await
            .unwrap_or(Reading::Unavailable);
        tracker.apply(reading);
        tokio::time::sleep(if tracker.state.active() || tracker.setup.is_some() {
            RUNNING
        } else {
            IDLE
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_finished_test_shows_only_the_outcome_recorded_for_its_run() {
        let started = |state: &mut State, run: u64| {
            let status = json!({"calibration": {"step": 1, "total": 4, "run": run}});
            let Action::Start(running) = state.step(Reading::Status(status)) else {
                panic!("not started");
            };
            state.confirm_started(running);
        };
        let ended = |run: u64, outcome: &str| {
            Reading::Status(
                json!({"calibration": null, "calibration_last": {"run": run, "outcome": outcome}}),
            )
        };
        let mut state = State::default();
        started(&mut state, 7);
        assert_eq!(
            state.step(ended(7, "succeeded")),
            Action::Finish(Outcome::Succeeded)
        );
        started(&mut state, 8);
        assert_eq!(
            state.step(ended(8, "failed")),
            Action::Finish(Outcome::Failed)
        );
        started(&mut state, 9);
        assert_eq!(
            state.step(ended(9, "cancelled")),
            Action::Finish(Outcome::Cancelled)
        );
        // A result for another run, or none, is not this test's.
        started(&mut state, 10);
        assert_eq!(state.step(ended(9, "succeeded")), Action::Clear);
        started(&mut state, 11);
        assert_eq!(
            state.step(Reading::Status(json!({"calibration": null}))),
            Action::Clear
        );
        // A service that stays away clears the row too.
        started(&mut state, 12);
        for _ in 0..MAX_TRANSIENT_MISSES {
            assert_eq!(state.step(Reading::Unavailable), Action::None);
        }
        assert_eq!(state.step(Reading::Unavailable), Action::Clear);
    }

    #[test]
    fn an_install_whose_result_cannot_be_read_never_shows_done() {
        let mut unknown = 0;
        for _ in 0..MAX_UNKNOWN_RESULTS {
            assert_eq!(confirmed_success(None, &mut unknown), SetupAction::None);
        }
        assert_eq!(confirmed_success(None, &mut unknown), SetupAction::Clear);
        assert_eq!(
            confirmed_success(Some(true), &mut 0),
            SetupAction::Finish(Outcome::Failed)
        );
        assert_eq!(
            confirmed_success(Some(false), &mut 0),
            SetupAction::Finish(Outcome::Succeeded)
        );
    }
}
