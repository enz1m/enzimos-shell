//! Per-app playback levels in the sound details: one slider per app with
//! playback streams. WirePlumber stores each app's level and restores it on
//! the app's next stream.

use super::{Message, Shell};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Change {
    Volume(u8),
    Mute(bool),
}

/// Slider drafts and the one `wpctl` change in flight per app; a newer draft
/// replaces a queued one, so a drag never builds a backlog.
#[derive(Default)]
pub(crate) struct State {
    drafts: BTreeMap<String, u8>,
    queued: BTreeMap<String, (Vec<u64>, Change)>,
    running: BTreeSet<String>,
}

impl State {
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
                if self.control_placing || !value.is_finite() {
                    return iced::Task::none();
                }
                let Some(app) = self.privacy.apps.iter().find(|app| app.key == key) else {
                    return iced::Task::none();
                };
                let percent = value.round().clamp(0.0, 100.0) as u8;
                let nodes = app.nodes.clone();
                self.app_audio.drafts.insert(key.clone(), percent);
                self.app_audio
                    .queued
                    .insert(key.clone(), (nodes, Change::Volume(percent)));
                self.app_audio_next(key)
            }
            Message::AppMute(key, muted) => {
                let Some(app) = self.privacy.apps.iter().find(|app| app.key == key) else {
                    return iced::Task::none();
                };
                let nodes = app.nodes.clone();
                self.app_audio
                    .queued
                    .insert(key.clone(), (nodes, Change::Mute(muted)));
                self.app_audio_next(key)
            }
            Message::AppAudioApplied(key) => {
                self.app_audio.running.remove(&key);
                self.app_audio_next(key)
            }
            _ => iced::Task::none(),
        }
    }

    fn app_audio_next(&mut self, key: String) -> iced::Task<Message> {
        if self.app_audio.running.contains(&key) {
            return iced::Task::none();
        }
        let Some((nodes, change)) = self.app_audio.queued.remove(&key) else {
            return iced::Task::none();
        };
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
