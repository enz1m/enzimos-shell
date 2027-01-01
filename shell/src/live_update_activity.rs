//! A running OS live update in the activity bar, even after Settings is closed.
//!
//! The shell is the only publisher, mirroring `backup_activity.rs` so an update
//! started from Settings or reconciled after restart shows exactly once.
use crate::activity::fit;
use crate::i18n::tr;
use crate::system_settings::live_updates::{Progress, failure_message};
use enzui_activity::{Job, Outcome, Publisher, Status, Visibility};
use serde_json::Value;
use std::time::Duration;

const IDLE: Duration = Duration::from_secs(15);
const RUNNING: Duration = Duration::from_secs(3);
const UNAVAILABLE: Duration = Duration::from_secs(120);

/// What `Query live-updates` reports while an update job is active.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub id: String,
    checking: bool,
    pub progress: Option<Progress>,
}

impl Running {
    pub fn from_status(status: &Value) -> Option<Self> {
        if status["mode"] != "managed" {
            return None;
        }
        let job = &status["job"];
        if !matches!(job["phase"].as_str(), Some("queued" | "running")) {
            return None;
        }
        let id = job["request_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .or_else(|| job["id"].as_str().filter(|id| !id.is_empty()))
            .or_else(|| job["review_sha256"].as_str().filter(|id| !id.is_empty()))
            .unwrap_or("live-update")
            .to_owned();
        let checking = job["kind"] == "check";
        Some(Self {
            checking,
            progress: Progress::published(&id, checking)
                .or_else(|| Progress::staged(&status["stage"])),
            id,
        })
    }

    pub fn status(&self) -> Status {
        let label = tr(if self.checking {
            "shell-updates-checking"
        } else {
            "shell-live-installing-title"
        });
        Status {
            detail: Progress::text(self.progress.as_ref()),
            progress: self
                .progress
                .and_then(|progress| progress.permille)
                // An activity without a value shows as moving, one at zero as empty.
                .filter(|permille| *permille > 0)
                .map(|permille| enzui_activity::Progress {
                    done: permille.into(),
                    total: 1000,
                    unit: enzui_activity::Unit::Items,
                }),
            ..Status::running(label)
        }
    }
}

/// How an update job that is no longer running ended, from the status read after it.
///
/// Only an explicit managed `"complete"` phase maps to [`Outcome::Succeeded`]. A null job,
/// non-managed mode, unknown phase, or still-running replacement returns `None` so the tracker
/// withdraws the job instead of flashing a false "Done".
pub fn outcome(status: &Value) -> Option<Outcome> {
    if status["mode"] != "managed" {
        return None;
    }
    match status["job"]["phase"].as_str() {
        Some("complete") => Some(Outcome::Succeeded),
        // Nothing went wrong: Settings and the update notice show the new list.
        Some("failed") if status["job"]["result"] == "review-changed" => None,
        Some("failed" | "refused" | "interrupted") => Some(Outcome::Failed),
        Some("cancelled") => Some(Outcome::Cancelled),
        _ => None,
    }
}

/// What did not happen and why, for an update job that failed.
fn failure(status: &Value, checking: bool) -> Status {
    let job = &status["job"];
    let reason = job["result"].as_str().or_else(|| job["message"].as_str());
    let (label, detail) = if job["phase"] == "interrupted" {
        (
            "shell-live-interrupted-title",
            tr("shell-live-interrupted-detail").into(),
        )
    } else {
        let label = if checking {
            "shell-live-check-failed-title"
        } else {
            "shell-live-failed-title"
        };
        (label, failure_message(reason.unwrap_or_default()))
    };
    Status {
        detail: fit(&detail, 160),
        ..Status::running(fit(tr(label), 96))
    }
}

struct Tracker {
    publisher: Option<Publisher>,
    job: Option<(Job, Running)>,
}

impl Tracker {
    /// The update may be replacing the service that reports it.
    fn advance(&mut self) {
        if let Some((job, shown)) = &mut self.job {
            let progress = Progress::published(&shown.id, shown.checking);
            if shown.progress != progress {
                shown.progress = progress;
                let _ = job.update(shown.status());
            }
        }
    }

    fn apply(&mut self, status: &Value) {
        match (Running::from_status(status), self.job.take()) {
            (Some(running), Some((job, shown))) if shown.id == running.id => {
                if shown != running {
                    let _ = job.update(running.status());
                }
                self.job = Some((job, running));
            }
            (Some(running), previous) => {
                // Superseded by a different job: drop the old handle (removes without false "Done").
                drop(previous);
                if self.publisher.is_none() {
                    self.publisher = Publisher::new("dev.enzim.Settings").ok();
                }
                self.job = self.publisher.as_ref().and_then(|publisher| {
                    publisher
                        .start_with_visibility(running.status(), Visibility::Always)
                        .ok()
                        .map(|job| {
                            let _ = job.set_symbol(Some("refresh-cw"));
                            (job, running)
                        })
                });
            }
            (None, Some((job, shown))) => {
                if let Some(terminal) = outcome(status) {
                    if terminal == Outcome::Failed {
                        let _ = job.update(failure(status, shown.checking));
                    }
                    let _ = job.finish(terminal);
                }
                // Otherwise drop `job` so unknown/null/non-managed status never reports false "Done".
            }
            (None, None) => {}
        }
    }
}

/// Notify the tray when a retry supersedes a failure, even if the whole
/// retry completed between two reads of the service.
pub fn subscription() -> iced::Subscription<()> {
    iced::Subscription::run(|| iced::stream::channel(1, follow))
}

async fn follow(mut events: iced::futures::channel::mpsc::Sender<()>) {
    use iced::futures::SinkExt as _;
    let mut failed = false;
    let mut tracker = Tracker {
        publisher: None,
        job: None,
    };
    loop {
        let wait = match crate::system_settings::enzimos::Backend::connect().await {
            Some(backend) => match backend.query("live-updates").await {
                Ok(status) => {
                    let was_running = tracker.job.is_some();
                    tracker.apply(&status);
                    if failed
                        && (Running::from_status(&status).is_some()
                            || outcome(&status) == Some(Outcome::Succeeded)
                            || crate::system_settings::live_updates::Overview::managed(&status)
                                .is_some_and(|view| view.restart_required()))
                    {
                        let _ = events.send(()).await;
                        failed = false;
                    } else if was_running && outcome(&status) == Some(Outcome::Failed) {
                        failed = true;
                    }
                    if tracker.job.is_some() { RUNNING } else { IDLE }
                }
                Err(_) if tracker.job.is_some() => {
                    tracker.advance();
                    RUNNING
                }
                Err(_) if failed => IDLE,
                Err(_) => UNAVAILABLE,
            },
            None if tracker.job.is_some() => {
                tracker.advance();
                RUNNING
            }
            None if failed => IDLE,
            None => UNAVAILABLE,
        };
        tokio::time::sleep(wait).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn maps_terminal_update_outcomes_without_false_success() {
        assert_eq!(
            outcome(&json!({"mode": "managed", "job": {"phase": "complete"}})),
            Some(Outcome::Succeeded)
        );
        assert_eq!(
            outcome(&json!({"mode": "managed", "job": {"phase": "failed"}})),
            Some(Outcome::Failed)
        );
        assert_eq!(
            outcome(
                &json!({"mode": "managed", "job": {"phase": "failed", "result": "review-changed"}})
            ),
            None
        );
        assert_eq!(
            outcome(&json!({"mode": "managed", "job": {"phase": "refused"}})),
            Some(Outcome::Failed)
        );
        assert_eq!(
            outcome(&json!({"mode": "managed", "job": {"phase": "interrupted"}})),
            Some(Outcome::Failed)
        );
        assert_eq!(
            outcome(&json!({"mode": "managed", "job": {"phase": "cancelled"}})),
            Some(Outcome::Cancelled)
        );
        // Null job, non-managed mode, unknown phase, or active replacement must never report Succeeded.
        assert_eq!(outcome(&json!({"mode": "managed", "job": null})), None);
        assert_eq!(
            outcome(&json!({"mode": "switching", "job": {"phase": "complete"}})),
            None
        );
        assert_eq!(
            outcome(&json!({"mode": "managed", "job": {"phase": "mystery"}})),
            None
        );
        assert_eq!(
            outcome(&json!({"mode": "managed", "job": {"phase": "running"}})),
            None
        );
    }
}
