//! Per-app playback levels in the sound details: one slider per app with
//! playback streams. WirePlumber stores each app's level and restores it on
//! the app's next stream.

use super::{Message, Shell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Change {
    Volume(u8),
    Mute(bool),
}

/// One change in flight per app, with at most one pending volume and mute change each.
#[derive(Default)]
pub(crate) struct State {
    drafts: BTreeMap<String, u8>,
    queued: BTreeMap<String, VecDeque<Change>>,
    running: BTreeSet<String>,
}

impl State {
    fn queue(&mut self, key: String, change: Change) {
        let queue = self.queued.entry(key).or_default();
        queue.retain(|pending| std::mem::discriminant(pending) != std::mem::discriminant(&change));
        queue.push_back(change);
    }

    fn take_next(&mut self, key: &str) -> Option<Change> {
        let queue = self.queued.get_mut(key)?;
        let next = queue.pop_front();
        if queue.is_empty() {
            self.queued.remove(key);
        }
        next
    }

    /// Drops settled drafts once the graph reports the applied levels.
    pub(crate) fn graph_updated(&mut self) {
        let running = &self.running;
        let queued = &self.queued;
        self.drafts
            .retain(|key, _| running.contains(key) || queued.contains_key(key));
    }

    pub(crate) fn draft(&self, key: &str) -> Option<u8> {
        self.drafts.get(key).copied()
    }
}

impl Shell {
    pub(crate) fn app_audio_message(&mut self, message: Message) -> iced::Task<Message> {
        match message {
            Message::AppVolume(key, value) => {
                if self.control_placing
                    || !value.is_finite()
                    || !self.privacy.apps.iter().any(|app| app.key == key)
                {
                    return iced::Task::none();
                }
                let percent = value.round().clamp(0.0, 100.0) as u8;
                self.app_audio.drafts.insert(key.clone(), percent);
                self.app_audio.queue(key.clone(), Change::Volume(percent));
                self.app_audio_next(key)
            }
            Message::AppMute(key, muted) => {
                if self.control_placing || !self.privacy.apps.iter().any(|app| app.key == key) {
                    return iced::Task::none();
                }
                self.app_audio.queue(key.clone(), Change::Mute(muted));
                self.app_audio_next(key)
            }
            Message::AppAudioApplied(key) => {
                self.app_audio.running.remove(&key);
                if !self.app_audio.queued.get(&key).is_some_and(|queue| {
                    queue
                        .iter()
                        .any(|change| matches!(change, Change::Volume(_)))
                }) {
                    self.app_audio.drafts.remove(&key);
                }
                self.app_audio_next(key)
            }
            _ => iced::Task::none(),
        }
    }

    fn app_audio_next(&mut self, key: String) -> iced::Task<Message> {
        if self.app_audio.running.contains(&key) {
            return iced::Task::none();
        }
        let Some(app) = self.privacy.apps.iter().find(|app| app.key == key) else {
            self.app_audio.queued.remove(&key);
            self.app_audio.drafts.remove(&key);
            return iced::Task::none();
        };
        let Some(change) = self.app_audio.take_next(&key) else {
            return iced::Task::none();
        };
        let nodes = app.nodes.clone();
        self.app_audio.running.insert(key.clone());
        let controls = self.controls.clone();
        iced::Task::perform(
            async move {
                let result = match change {
                    Change::Volume(percent) => controls.set_stream_volume(&nodes, percent).await,
                    Change::Mute(muted) => controls.set_stream_mute(&nodes, muted).await,
                };
                if let Err(error) = result {
                    eprintln!("enzui-shell: app volume: {error}");
                }
            },
            move |()| Message::AppAudioApplied(key),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_mute_survives_slider_changes() {
        let mut state = State::default();
        state.queue("player".into(), Change::Volume(10));
        state.queue("player".into(), Change::Mute(true));
        state.queue("player".into(), Change::Volume(20));
        assert_eq!(state.take_next("player"), Some(Change::Mute(true)));
        assert_eq!(state.take_next("player"), Some(Change::Volume(20)));
        assert_eq!(state.take_next("player"), None);
    }
}
