//! A running encrypted backup in the activity bar, whoever started it.
//!
//! The shell is the only publisher, so a backup started from Settings, by the
//! schedule or by plugging in the drive shows exactly once, also after
//! Settings is closed.
use crate::activity::fit;
use crate::i18n::tr;
use crate::system_settings::backup_remote::error_message;
use enzui_activity::{Job, Outcome, Publisher, Status, Visibility};
use iced::futures::SinkExt;
use serde_json::Value;
use std::time::Duration;

const IDLE: Duration = Duration::from_secs(15);
const RUNNING: Duration = Duration::from_secs(3);
const UNAVAILABLE: Duration = Duration::from_secs(120);

/// What `Query backups` says under `running`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub since: i64,
    pub phase: String,
    pub target: String,
}

impl Running {
    pub fn from_status(status: &Value) -> Option<Self> {
        let running = status.get("running").filter(|value| value.is_object())?;
        Some(Self {
            since: running["since"].as_i64()?,
            phase: running["phase"].as_str().unwrap_or_default().to_owned(),
            target: running["target"].as_str().unwrap_or_default().to_owned(),
        })
    }

    pub fn status(&self) -> Status {
        let label = match (self.phase.as_str(), self.target.as_str()) {
            ("copying", _) => tr("shell-backup-activity-copying"),
            (_, "share") => tr("shell-backup-activity-to-share"),
            _ => tr("shell-backup-activity-to-drive"),
        };
        let detail = match self.phase.as_str() {
            "capturing" => tr("shell-backup-activity-capturing"),
            "transferring" | "copying" => tr("shell-backup-activity-transferring"),
            "finishing" => tr("shell-backup-activity-finishing"),
            _ => tr("shell-backup-activity-preparing"),
        };
        Status {
            detail: detail.to_owned(),
            ..Status::running(label)
        }
    }
}

/// How a run that is no longer reported ended, from the status read after it.
pub fn outcome(status: &Value, since: i64) -> Outcome {
    let run = &status["run"];
    let failed_after = run["state"] == "failed"
        && run["at"]
            .as_i64()
            .or_else(|| run["since"].as_i64())
            .unwrap_or(0)
            >= since;
    if failed_after {
        Outcome::Failed
    } else {
        Outcome::Succeeded
    }
}

/// Why the last run failed, or where to look when System1 gives no known reason.
fn reason(status: &Value) -> String {
    let unknown = error_message("");
    status["run"]["code"]
        .as_str()
        .map(error_message)
        .filter(|reason| *reason != unknown)
        .unwrap_or_else(|| tr("shell-backup-notice-failed-body").into())
}

/// Whether the newest run ended well, so an earlier failure no longer matters.
fn recovered(status: &Value) -> bool {
    Running::from_status(status).is_none() && status["run"]["state"] == "ok"
}

struct Tracker {
    publisher: Option<Publisher>,
    job: Option<(Job, Running)>,
    /// A run failed and none has succeeded since.
    failed: bool,
}

impl Tracker {
    fn finish(&mut self, job: &Job, status: &Value, since: i64) {
        let outcome = outcome(status, since);
        if outcome == Outcome::Failed {
            self.failed = true;
            let _ = job.update(Status {
                detail: fit(&reason(status), 160),
                ..Status::running(fit(tr("shell-backup-notice-failed-title"), 96))
            });
        }
        let _ = job.finish(outcome);
    }

    fn apply(&mut self, status: &Value) {
        match (Running::from_status(status), self.job.take()) {
            (Some(running), Some((job, shown))) if shown.since == running.since => {
                if shown != running {
                    let _ = job.update(running.status());
                }
                self.job = Some((job, running));
            }
            (Some(running), previous) => {
                if let Some((job, shown)) = previous {
                    self.finish(&job, status, shown.since);
                }
                if self.publisher.is_none() {
                    self.publisher = Publisher::new("dev.enzim.Settings").ok();
                }
                self.job = self.publisher.as_ref().and_then(|publisher| {
                    publisher
                        .start_with_visibility(running.status(), Visibility::Always)
                        .ok()
                        .map(|job| {
                            let _ = job.set_symbol(Some("hard-drive"));
                            (job, running)
                        })
                });
            }
            (None, Some((job, shown))) => {
                self.finish(&job, status, shown.since);
            }
            (None, None) => {}
        }
    }
}

/// Follows the backup status for the whole session. It yields when a backup
/// succeeds after a failed one.
pub fn subscription() -> iced::Subscription<()> {
    iced::Subscription::run(|| iced::stream::channel(1, follow))
}

async fn follow(mut output: iced::futures::channel::mpsc::Sender<()>) {
    let mut tracker = Tracker {
        publisher: None,
        job: None,
        failed: false,
    };
    let mut unasked = Duration::ZERO;
    loop {
        // Check for a backup unit before querying System1 to let the service exit while idle.
        // Query once more to collect the tracked run's outcome. A short run can start and
        // end between two looks, so a shown failure is checked again now and then.
        if tracker.job.is_none()
            && !(tracker.failed && unasked >= UNAVAILABLE)
            && backup_unit_active().await == Some(false)
        {
            tokio::time::sleep(IDLE).await;
            unasked += IDLE;
            continue;
        }
        unasked = Duration::ZERO;
        let wait = match crate::system_settings::enzimos::Backend::connect().await {
            Some(backend) => match backend.query("backups").await {
                Ok(status) => {
                    tracker.apply(&status);
                    if tracker.failed && recovered(&status) {
                        tracker.failed = false;
                        let _ = output.send(()).await;
                    }
                    if tracker.job.is_some() { RUNNING } else { IDLE }
                }
                // A backup that is finishing can keep the drive too busy to answer in time.
                Err(_) if tracker.job.is_some() => RUNNING,
                Err(_) => UNAVAILABLE,
            },
            None => UNAVAILABLE,
        };
        tokio::time::sleep(wait).await;
    }
}

/// What systemd's `ListUnitsByPatterns` returns for each unit.
type Unit = (
    String,
    String,
    String,
    String,
    String,
    String,
    zbus::zvariant::OwnedObjectPath,
    u32,
    String,
    zbus::zvariant::OwnedObjectPath,
);
type UnitQuery = (&'static [&'static str], &'static [&'static str]);
const BACKUP_UNITS: UnitQuery = (
    &["active", "activating", "deactivating", "reloading"],
    &["enzimos-backup*.service"],
);

/// Whether a backup service runs: scheduled, manual and drive-attached runs
/// are all `enzimos-backup*` units. `None` when systemd cannot be asked.
async fn backup_unit_active() -> Option<bool> {
    let units: Vec<Unit> = crate::bus::system()
        .await?
        .call_method(
            Some("org.freedesktop.systemd1"),
            "/org/freedesktop/systemd1",
            Some("org.freedesktop.systemd1.Manager"),
            "ListUnitsByPatterns",
            &BACKUP_UNITS,
        )
        .await
        .ok()?
        .body()
        .deserialize()
        .ok()?;
    Some(!units.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_failure_is_settled_only_by_a_finished_good_run() {
        let failed = json!({"run":{"state":"failed","at":20}});
        assert_eq!(outcome(&failed, 10), Outcome::Failed);
        assert!(!recovered(&failed));
        assert!(!recovered(
            &json!({"run":{"state":"waiting-for-drive","at":30}})
        ));
        assert!(!recovered(
            &json!({"run":{"state":"ok","at":5},"running":{"since":40}})
        ));
        assert!(recovered(&json!({"run":{"state":"ok","at":40}})));
    }
}
