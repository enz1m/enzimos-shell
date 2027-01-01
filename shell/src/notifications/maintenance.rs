//! Changes that need attention outside Settings.
use crate::desktop_session::{Mode, mode, remote};
use crate::system_settings::{
    SystemSettings,
    live_updates::{Outcome, Overview, Review, RuntimeDamage, failure_message},
};
use iced::futures::SinkExt;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Update(Option<Update>),
    Storage(bool),
    TemporarySettings(TemporarySettings),
}

/// Why this login uses settings that end with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemporarySettings {
    DiskFull,
    Unusable,
    Crashes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Update {
    Damaged(RuntimeDamage),
    Incomplete(Option<RuntimeDamage>),
    /// `system_copy`: the update went into a copy that lacks later apps.
    RepairRestart {
        system_copy: bool,
    },
    Restart {
        system_copy: bool,
    },
    ChangesMissing {
        folders: bool,
    },
    Attention,
    /// Why the last update did not finish.
    Failed(&'static str),
    Available {
        count: u64,
        removals: u64,
    },
}

/// Choose the same notice for an immediate desktop change and a periodic refresh.
pub fn update(view: &Overview) -> Option<Update> {
    if view.running || view.preview || view.switching.is_some() {
        None
    } else if view.restart_required() {
        let system_copy = view.depthcharge;
        Some(if view.repair_pending {
            Update::RepairRestart { system_copy }
        } else {
            Update::Restart { system_copy }
        })
    } else if view.changes_missing {
        Some(Update::ChangesMissing {
            folders: !view.missing_folders.is_empty(),
        })
    } else if view.incomplete || view.recovery_required {
        Some(Update::Incomplete(view.damage))
    } else if let Some(Outcome::Failed(reason)) = &view.last
        // Newer updates only replaced the list, which is ready to install.
        && !(reason == "review-changed" && matches!(view.review, Review::Available { .. }))
    {
        Some(Update::Failed(failure_message(reason)))
    } else if view.interrupted
        || view.repair.is_some()
        || matches!(view.last, Some(Outcome::Interrupted))
    {
        Some(Update::Attention)
    } else if let Some(damage) = view.damage {
        Some(Update::Damaged(damage))
    } else if let Review::Available {
        count, removals, ..
    } = view.review
        && (count > 0 || removals > 0)
    {
        Some(Update::Available { count, removals })
    } else if let Review::Metered { count, .. } = view.review
        && count > 0
    {
        Some(Update::Available { count, removals: 0 })
    } else {
        None
    }
}

#[derive(Default)]
struct Space {
    pending: bool,
    low: bool,
}

impl Space {
    fn sample(&mut self, free: u64, total: u64) -> Option<Change> {
        // A tenth of the disk, at least 5 GiB and at most 20 GiB.
        let threshold = (total / 10).clamp(5 << 30, 20 << 30);
        let low = if self.low {
            free < threshold + threshold / 2
        } else {
            free < threshold
        };
        if low && !self.pending {
            self.pending = true;
            return None;
        }
        self.pending = low;
        (std::mem::replace(&mut self.low, low) != low).then_some(Change::Storage(low))
    }
}

/// Takes the launcher's note, so a restarted Shell does not repeat the notice.
fn take_temporary_settings() -> Option<TemporarySettings> {
    let note = std::path::PathBuf::from(std::env::var_os("ENZUI_HYPR_RUNROOT")?)
        .join("temporary-settings");
    let reason = std::fs::read_to_string(&note).ok()?;
    std::fs::remove_file(note).ok()?;
    Some(match reason.as_str() {
        "full" => TemporarySettings::DiskFull,
        "crashes" => TemporarySettings::Crashes,
        _ => TemporarySettings::Unusable,
    })
}

pub fn changes() -> impl iced::futures::Stream<Item = Change> {
    iced::stream::channel(2, async |mut output| {
        if mode() != Mode::Installed || remote() {
            return;
        }
        // Let the notification service start first.
        tokio::time::sleep(Duration::from_secs(5)).await;
        if let Some(reason) = take_temporary_settings()
            && output.send(Change::TemporarySettings(reason)).await.is_err()
        {
            return;
        }
        let settings = SystemSettings::from_environment();
        let mut last = None;
        let mut space = Space::default();
        // The first sign-in after an update of a Googlebook can lack changes.
        let mut wait = if crate::googlebook_light_bar::googlebook() {
            5
        } else {
            120
        };
        loop {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            wait = 120;
            if let Some(Ok(view)) = settings.live_updates().await {
                let current = update(&view);
                if current != last {
                    last = current;
                    if output.send(Change::Update(current)).await.is_err() {
                        return;
                    }
                }
            }
            if let Some(home) = std::env::var_os("HOME")
                && let Ok(Ok(stat)) =
                    tokio::task::spawn_blocking(move || rustix::fs::statvfs(home)).await
                && let Some(change) = space.sample(
                    stat.f_bavail.saturating_mul(stat.f_frsize),
                    stat.f_blocks.saturating_mul(stat.f_frsize),
                )
                && output.send(change).await.is_err()
            {
                return;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system_settings::live_updates::Activation;
    #[test]
    fn only_a_finished_healthy_update_can_offer_restart() {
        let mut view = Overview::host(&serde_json::Value::Null);
        view.activation = Some(Activation::Restart(vec![]));
        assert_eq!(update(&view), Some(Update::Restart { system_copy: false }));
        view.damage = Some(RuntimeDamage::Desktop);
        assert_eq!(update(&view), Some(Update::Restart { system_copy: false }));
        view.repair_pending = true;
        assert_eq!(
            update(&view),
            Some(Update::RepairRestart { system_copy: false })
        );
        view.activation = None;
        view.changes_missing = true;
        assert_eq!(
            update(&view),
            Some(Update::ChangesMissing { folders: false })
        );
        view.changes_missing = false;
        view.incomplete = true;
        assert_eq!(update(&view), Some(Update::Incomplete(view.damage)));
        view.incomplete = false;
        view.interrupted = true;
        assert_eq!(update(&view), Some(Update::Attention));
        view.last = Some(Outcome::Failed(String::new()));
        assert_eq!(update(&view), Some(Update::Failed(failure_message(""))));
        view.running = true;
        assert_eq!(update(&view), None);
    }
}
