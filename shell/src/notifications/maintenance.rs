//! Changes that need attention outside Settings.
use crate::desktop_session::{Mode, mode, remote};
use crate::system_settings::{
    SystemSettings,
    live_updates::{Outcome, Overview},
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
    Restart,
    Attention,
    Failed,
}

/// Choose the same notice for an immediate desktop change and a periodic refresh.
pub fn update(view: &Overview) -> Option<Update> {
    if view.running || view.preview || view.switching.is_some() {
        None
    } else if matches!(view.last, Some(Outcome::Failed(_))) {
        Some(Update::Failed)
    } else if view.interrupted
        || view.repair.is_some()
        || matches!(view.last, Some(Outcome::Interrupted))
    {
        Some(Update::Attention)
    } else if view.restart_required() {
        Some(Update::Restart)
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
        let threshold = (total / 20).min(2 << 30);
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
        view.interrupted = true;
        assert_eq!(update(&view), Some(Update::Attention));
        view.last = Some(Outcome::Failed(String::new()));
        assert_eq!(update(&view), Some(Update::Failed));
        view.running = true;
        assert_eq!(update(&view), None);
    }

    #[test]
    fn space_warning_requires_two_samples_and_room_to_recover() {
        let mut space = Space::default();
        for (free, change) in [
            (4, None),
            (6, None),
            (4, None),
            (4, Some(true)),
            (3, None),
            (6, None),
            (8, Some(false)),
        ] {
            assert_eq!(space.sample(free, 100), change.map(Change::Storage));
        }
    }
}
