//! A running OS live update in the activity bar, even after Settings is closed.
//!
//! The shell is the only publisher, mirroring `backup_activity.rs` so an update
//! started from Settings or reconciled after restart shows exactly once.
use crate::i18n::tr;
use crate::system_settings::live_updates::Stage;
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
    pub stage: Option<Stage>,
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
        let stage = match status["stage"].as_str() {
            Some("downloading") => Some(Stage::Downloading),
            Some("saving") => Some(Stage::Saving),
            Some("installing") => Some(Stage::Installing),
            Some("finishing") => Some(Stage::Finishing),
            _ => None,
        };
        Some(Self { id, stage })
    }

    pub fn status(&self) -> Status {
        let label = tr("shell-live-installing-title");
        let detail = match self.stage {
            Some(Stage::Downloading) => tr("shell-live-stage-downloading"),
            Some(Stage::Saving) => tr("shell-live-stage-saving"),
            Some(Stage::Installing) => tr("shell-live-stage-installing"),
            Some(Stage::Finishing) => tr("shell-live-stage-finishing"),
            None => tr("shell-starting"),
        };
        Status {
            detail: detail.to_owned(),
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
        Some("failed" | "refused" | "interrupted") => Some(Outcome::Failed),
        Some("cancelled") => Some(Outcome::Cancelled),
        _ => None,
    }
}

struct Tracker {
    publisher: Option<Publisher>,
    job: Option<(Job, Running)>,
}

impl Tracker {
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
            (None, Some((job, _))) => {
                if let Some(terminal) = outcome(status) {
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
                Err(_) if tracker.job.is_some() || failed => IDLE,
                Err(_) => UNAVAILABLE,
            },
            None if tracker.job.is_some() || failed => IDLE,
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
