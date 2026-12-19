//! Background AI device calibration in the Shell bar's active-processes indicator.
use crate::i18n::tr;
use enzui_activity::{Job, Outcome, Progress, Publisher, Status, Unit, Visibility};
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

/// Active calibration progress reported by `enzimos-inference` `/status`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub step: u64,
    pub total: u64,
}

impl Running {
    pub fn from_status(status: &Value) -> Option<Self> {
        let cal = status.get("calibration").filter(|v| v.is_object())?;
        let total = cal["total"].as_u64().filter(|&n| n > 0)?;
        let step = cal["step"].as_u64().unwrap_or(0).min(total);
        Some(Self { step, total })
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
                        return Action::Finish(Outcome::Cancelled);
                    }
                } else {
                    self.pending_start = false;
                }
                Action::None
            }
            Reading::Status(status) => {
                self.misses = 0;
                match (Running::from_status(&status), self.shown.as_ref()) {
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
                    (None, Some(_)) => {
                        self.shown = None;
                        self.pending_start = false;
                        Action::Finish(Outcome::Succeeded)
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
}

impl Tracker {
    fn apply(&mut self, reading: Reading) {
        match self.state.step(reading) {
            Action::None => {}
            Action::Start(running) => {
                if self.publisher.is_none() {
                    self.publisher = Publisher::new("dev.enzim.Settings").ok();
                }
                self.job = self.publisher.as_ref().and_then(|publisher| {
                    publisher
                        .start_with_visibility(running.status(), Visibility::Always)
                        .ok()
                });
                if self.job.is_some() {
                    self.state.confirm_started(running);
                } else {
                    // Drop a stale publisher connection so the next poll reconnects.
                    self.publisher = None;
                }
            }
            Action::Update(running) => {
                if let Some(job) = &self.job {
                    let _ = job.update(running.status());
                }
            }
            Action::Finish(outcome) => {
                if let Some(job) = self.job.take() {
                    let _ = job.finish(outcome);
                }
            }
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

/// Follows background AI calibration for the whole session; it never yields.
pub fn subscription() -> iced::Subscription<()> {
    iced::Subscription::run(|| iced::futures::stream::once(follow()))
}

async fn follow() {
    let mut tracker = Tracker {
        publisher: None,
        job: None,
        state: State::default(),
    };
    loop {
        let reading = tokio::task::spawn_blocking(read_status)
            .await
            .unwrap_or(Reading::Unavailable);
        tracker.apply(reading);
        tokio::time::sleep(if tracker.state.active() {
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
    fn parses_running_calibration_and_maps_step_progress() {
        assert!(Running::from_status(&json!({"calibration": null})).is_none());
        assert!(Running::from_status(&json!({"calibration": {"step": 0, "total": 0}})).is_none());
        let run = Running::from_status(&json!({"calibration": {"step": 2, "total": 5}})).unwrap();
        assert_eq!(run, Running { step: 2, total: 5 });
        let status = run.status();
        assert_eq!(status.label, tr("shell-ai-calibration-activity"));
        assert_eq!(
            status.progress,
            Some(Progress {
                done: 2,
                total: 5,
                unit: Unit::Steps,
            })
        );
    }

    #[test]
    fn http_status_parser_rejects_non_200_json_responses() {
        let err_resp = b"HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\n\r\n{\"error\":\"boom\"}";
        assert_eq!(parse_http_status_json(err_resp), Reading::Unavailable);

        let ok_resp = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"calibration\":{\"step\":1,\"total\":4}}";
        assert_eq!(
            parse_http_status_json(ok_resp),
            Reading::Status(json!({"calibration": {"step": 1, "total": 4}}))
        );
    }

    #[test]
    fn publication_failure_retries_until_job_is_created() {
        let mut state = State::default();
        let step1 = Running { step: 1, total: 6 };
        let step2 = Running { step: 2, total: 6 };
        assert_eq!(
            state.step(Reading::Status(json!({"calibration": {"step": 1, "total": 6}}))),
            Action::Start(step1.clone())
        );
        // Simulate publication failure: confirm_started is NOT called.
        assert!(state.active());
        assert!(state.shown.is_none());
        // Next poll retries Start instead of silently skipping or trying Update without a job.
        assert_eq!(
            state.step(Reading::Status(json!({"calibration": {"step": 2, "total": 6}}))),
            Action::Start(step2.clone())
        );
        state.confirm_started(step2);
        assert!(state.shown.is_some());
        assert_eq!(
            state.step(Reading::Status(json!({"calibration": {"step": 3, "total": 6}}))),
            Action::Update(Running { step: 3, total: 6 })
        );
    }

    #[test]
    fn transient_read_failure_keeps_indicator_alive_until_completion_or_disable() {
        let mut state = State::default();
        let step1 = Running { step: 1, total: 8 };
        assert_eq!(
            state.step(Reading::Status(json!({"calibration": {"step": 1, "total": 8}}))),
            Action::Start(step1.clone())
        );
        state.confirm_started(step1);
        // Transient socket/read failure while enabled does not prematurely dismiss the pill.
        assert_eq!(state.step(Reading::Unavailable), Action::None);
        assert_eq!(state.step(Reading::Unavailable), Action::None);
        assert_eq!(
            state.step(Reading::Status(json!({"calibration": {"step": 5, "total": 8}}))),
            Action::Update(Running { step: 5, total: 8 })
        );
        // Normal completion finishes with Succeeded.
        assert_eq!(
            state.step(Reading::Status(json!({"calibration": null}))),
            Action::Finish(Outcome::Succeeded)
        );
        // Disabling local AI mid-run finishes with Cancelled.
        let step2 = Running { step: 2, total: 8 };
        assert_eq!(
            state.step(Reading::Status(json!({"calibration": {"step": 2, "total": 8}}))),
            Action::Start(step2.clone())
        );
        state.confirm_started(step2);
        assert_eq!(
            state.step(Reading::Disabled),
            Action::Finish(Outcome::Cancelled)
        );
    }
}
