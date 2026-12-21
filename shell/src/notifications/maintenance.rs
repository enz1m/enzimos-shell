//! Changes that need attention outside Settings.
use crate::desktop_session::{Mode, mode, remote};
use crate::system_settings::{
    SystemSettings,
    live_updates::{Outcome, Overview, Review, RuntimeDamage},
};
use iced::futures::SinkExt;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Update(Option<Update>),
    Storage(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Update {
    Damaged(RuntimeDamage),
    Incomplete(Option<RuntimeDamage>),
    RepairRestart,
    Restart,
    Attention,
    Failed,
    Available { count: u64, removals: u64 },
}

/// Choose the same notice for an immediate desktop change and a periodic refresh.
pub fn update(view: &Overview) -> Option<Update> {
    if view.running || view.preview || view.switching.is_some() {
        None
    } else if view.restart_required() {
        Some(if view.repair_pending {
            Update::RepairRestart
        } else {
            Update::Restart
        })
    } else if view.incomplete || view.recovery_required {
        Some(Update::Incomplete(view.damage))
    } else if matches!(view.last, Some(Outcome::Failed(_))) {
        Some(Update::Failed)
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

pub fn changes() -> impl iced::futures::Stream<Item = Change> {
    iced::stream::channel(2, async |mut output| {
        if mode() != Mode::Installed || remote() {
            return;
        }
        let settings = SystemSettings::from_environment();
        let mut last = None;
        let mut space = Space::default();
        loop {
            tokio::time::sleep(Duration::from_secs(120)).await;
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
        assert_eq!(update(&view), Some(Update::Restart));
        view.damage = Some(RuntimeDamage::Desktop);
        assert_eq!(update(&view), Some(Update::Restart));
        view.repair_pending = true;
        assert_eq!(update(&view), Some(Update::RepairRestart));
        view.activation = None;
        view.incomplete = true;
        assert_eq!(update(&view), Some(Update::Incomplete(view.damage)));
        view.incomplete = false;
        view.interrupted = true;
        assert_eq!(update(&view), Some(Update::Attention));
        view.last = Some(Outcome::Failed(String::new()));
        assert_eq!(update(&view), Some(Update::Failed));
        view.running = true;
        assert_eq!(update(&view), None);
    }

    #[test]
    fn available_updates_post_notice_and_withdraw_when_installed() {
        let mut view = Overview::host(&serde_json::Value::Null);
        assert_eq!(update(&view), None);
        view.review = Review::Available {
            count: 3,
            removals: 0,
            download_bytes: None,
            packages: vec![],
            removed: vec![],
            review_sha256: String::new(),
            predicted: None,
        };
        assert_eq!(
            update(&view),
            Some(Update::Available {
                count: 3,
                removals: 0
            })
        );
        view.review = Review::Metered {
            count: 2,
            download_bytes: None,
        };
        assert_eq!(
            update(&view),
            Some(Update::Available {
                count: 2,
                removals: 0
            })
        );
        view.running = true;
        assert_eq!(update(&view), None);
        view.running = false;
        view.review = Review::UpToDate;
        assert_eq!(update(&view), None);
    }

    #[test]
    fn low_space_needs_two_samples_and_clears_with_margin() {
        let gib = 1u64 << 30;
        let mut space = Space::default();
        // A tenth of a 100 GiB disk: 10 GiB.
        assert_eq!(space.sample(9 * gib, 100 * gib), None);
        assert_eq!(
            space.sample(9 * gib, 100 * gib),
            Some(Change::Storage(true))
        );
        assert_eq!(space.sample(14 * gib, 100 * gib), None);
        assert_eq!(
            space.sample(16 * gib, 100 * gib),
            Some(Change::Storage(false))
        );
        // At least 5 GiB on a small disk, at most 20 GiB on a large one.
        let mut small = Space::default();
        assert_eq!(small.sample(4 * gib, 32 * gib), None);
        assert_eq!(small.sample(4 * gib, 32 * gib), Some(Change::Storage(true)));
        let mut large = Space::default();
        assert_eq!(large.sample(25 * gib, 2000 * gib), None);
        assert_eq!(large.sample(25 * gib, 2000 * gib), None);
    }
}
